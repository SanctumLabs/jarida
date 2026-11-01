use serde::Serialize;

/// `ApiErrorData` is the response data format for all error responses
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiErrorData {
    pub message: String,
}
