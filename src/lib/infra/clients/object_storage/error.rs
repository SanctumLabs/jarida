use thiserror::Error;

/// Why an object storage call failed.
///
/// It carries a message only: never a vendor error type and never a credential, so a caller
/// can log it and the interface stays independent of the store behind it.
#[derive(Debug, Error)]
#[error("object storage error: {message}")]
pub struct ObjectStorageError {
    message: String,
}

impl ObjectStorageError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}
