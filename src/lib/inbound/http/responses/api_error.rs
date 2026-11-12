use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::http::{StatusCode, header};
use actix_web::{HttpResponse, ResponseError};
use chrono::{DateTime, Utc};
use thiserror::Error;

/// Errors returned by HTTP handlers. Each variant maps to one HTTP status code and is rendered
/// as an [`ApiResponseBody`] carrying an error message.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),

    /// Sent with `WWW-Authenticate: Bearer`, as RFC 6750 asks.
    #[error("{0}")]
    Unauthorized(String),

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the admin handlers return it in Task 12")
    )]
    #[error("{0}")]
    Forbidden(String),

    #[error("{0}")]
    Conflict(String),

    #[error("{0}")]
    NotFound(String),

    #[error("{0}")]
    Gone(String),

    /// Sent with a `Retry-After` header saying how many seconds to wait.
    #[error("{message}")]
    TooManyRequests {
        message: String,
        retry_after_seconds: u64,
    },

    /// The message is logged but never sent to the client.
    #[error("{0}")]
    InternalServerError(String),

    /// The message is logged but never sent to the client.
    #[error("{0}")]
    ServiceUnavailable(String),
}

impl ApiError {
    /// A `429` telling the client to retry at `retry_at`.
    pub fn too_many_requests(message: String, retry_at: DateTime<Utc>) -> Self {
        // Round up, so a client that waits exactly this long is allowed.
        let wait = retry_at - Utc::now();
        let seconds = (wait.num_milliseconds().max(0) as u64).div_ceil(1000);
        Self::TooManyRequests {
            message,
            retry_after_seconds: seconds,
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        // `{:#}` keeps the whole context chain: this is where an internal error gets logged.
        Self::InternalServerError(format!("{e:#}"))
    }
}

impl ResponseError for ApiError {
    fn status_code(&self) -> StatusCode {
        match self {
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden(_) => StatusCode::FORBIDDEN,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::Gone(_) => StatusCode::GONE,
            ApiError::TooManyRequests { .. } => StatusCode::TOO_MANY_REQUESTS,
            ApiError::InternalServerError(_) => StatusCode::INTERNAL_SERVER_ERROR,
            ApiError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    fn error_response(&self) -> HttpResponse {
        let status = self.status_code();
        let message = match self {
            ApiError::InternalServerError(e) => {
                tracing::error!("{}", e);
                "Internal server error".to_string()
            }
            ApiError::ServiceUnavailable(e) => {
                tracing::error!("{}", e);
                "Service unavailable".to_string()
            }
            ApiError::BadRequest(message)
            | ApiError::Unauthorized(message)
            | ApiError::Forbidden(message)
            | ApiError::Conflict(message)
            | ApiError::NotFound(message)
            | ApiError::Gone(message)
            | ApiError::TooManyRequests { message, .. } => message.clone(),
        };

        let mut response = HttpResponse::build(status);
        if let ApiError::TooManyRequests {
            retry_after_seconds,
            ..
        } = self
        {
            response.insert_header((header::RETRY_AFTER, retry_after_seconds.to_string()));
        }
        if matches!(self, ApiError::Unauthorized(_)) {
            response.insert_header((header::WWW_AUTHENTICATE, "Bearer"));
        }
        response.json(ApiResponseBody::new_error(status, message))
    }
}

#[cfg(test)]
mod tests {
    use super::ApiError;
    use actix_web::ResponseError;

    #[test]
    fn unauthorized_responses_carry_www_authenticate() {
        let response = ApiError::Unauthorized("no".to_string()).error_response();

        assert_eq!(response.status().as_u16(), 401);
        assert_eq!(
            response.headers().get("WWW-Authenticate").unwrap(),
            "Bearer"
        );
    }

    #[test]
    fn forbidden_is_403_without_a_challenge() {
        let response = ApiError::Forbidden("no".to_string()).error_response();

        assert_eq!(response.status().as_u16(), 403);
        assert!(response.headers().get("WWW-Authenticate").is_none());
    }
}
