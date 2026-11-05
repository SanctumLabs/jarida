use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::http::{StatusCode, header};
use actix_web::{HttpResponse, ResponseError};
use thiserror::Error;

/// Errors returned by HTTP handlers. Each variant maps to one HTTP status code and is rendered
/// as an [`ApiResponseBody`] carrying an error message.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),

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
        response.json(ApiResponseBody::new_error(status, message))
    }
}
