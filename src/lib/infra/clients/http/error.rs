use std::fmt;
use thiserror::Error;

/// Upper bound on how much of an error response body is kept on [`HttpError::Status`].
pub const MAX_ERROR_BODY_BYTES: usize = 512;

/// Why an HTTP call failed.
///
/// The `Status` body is kept for callers that need it, but it is never printed by
/// `Debug` or `Display`, because response bodies can carry personal data.
#[derive(Error)]
pub enum HttpError {
    /// The request timed out, or failed after it may have been sent (a reset, an EOF, a
    /// truncated body), so whether the remote host acted on it is unknown.
    #[error("request timed out")]
    Timeout,
    #[error("could not connect to the remote host")]
    Connection,
    #[error("remote host answered with status {status}")]
    Status {
        status: u16,
        body: String,
        /// A 429's or 503's `Retry-After`, when given in seconds.
        retry_after: Option<std::time::Duration>,
    },
    #[error("response body could not be decoded")]
    Decode,
    /// A 2xx response body was larger than the client's `max_response_bytes`. Never retried,
    /// and the server answered, so the circuit breaker does not count it as a failure.
    #[error("the response body exceeded the size limit")]
    ResponseTooLarge,
    #[error("invalid request: {reason}")]
    InvalidRequest { reason: String },
    #[error("circuit breaker is open")]
    CircuitOpen,
}

impl fmt::Debug for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("Timeout"),
            Self::Connection => f.write_str("Connection"),
            Self::Status { status, .. } => f
                .debug_struct("Status")
                .field("status", status)
                .finish_non_exhaustive(),
            Self::Decode => f.write_str("Decode"),
            Self::ResponseTooLarge => f.write_str("ResponseTooLarge"),
            Self::InvalidRequest { reason } => f
                .debug_struct("InvalidRequest")
                .field("reason", reason)
                .finish(),
            Self::CircuitOpen => f.write_str("CircuitOpen"),
        }
    }
}

/// Lossily decodes `bytes` as UTF-8 and cuts the result to at most
/// [`MAX_ERROR_BODY_BYTES`] bytes, on a character boundary.
pub(super) fn truncated_body(bytes: &[u8]) -> String {
    let mut body = String::from_utf8_lossy(bytes).into_owned();
    if body.len() > MAX_ERROR_BODY_BYTES {
        let mut end = MAX_ERROR_BODY_BYTES;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        body.truncate(end);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_error_debug_and_display_omit_the_body() {
        let error = HttpError::Status {
            status: 422,
            body: "ursula@example.com".into(),
            retry_after: None,
        };
        assert!(!format!("{error:?}").contains("ursula"));
        assert!(!format!("{error}").contains("ursula"));
    }

    #[test]
    fn response_too_large_says_so_without_any_body() {
        let error = HttpError::ResponseTooLarge;
        assert_eq!(
            error.to_string(),
            "the response body exceeded the size limit"
        );
        assert_eq!(format!("{error:?}"), "ResponseTooLarge");
    }

    #[test]
    fn truncated_body_is_at_most_512_bytes_and_valid_utf8() {
        let input = "é".repeat(600);
        let body = truncated_body(input.as_bytes());
        assert!(body.len() <= MAX_ERROR_BODY_BYTES);
        assert!(!body.is_empty());
    }

    #[test]
    fn truncated_body_survives_non_utf8_bytes() {
        let _ = truncated_body(&[0xff, 0xfe]);
    }
}
