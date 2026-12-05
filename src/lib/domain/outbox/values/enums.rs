use chrono::TimeDelta;

/// A failed send. The text never includes a response body, an address or a token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("retryable send failure: {0}")]
    Retryable(String),
    #[error("send rejected: {0}")]
    Rejected(String),
}

/// What a delivery handler decided about one claimed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryResult {
    Delivered,
    Discarded(String),
    Dead(String),
    Retryable(String),
}

impl From<SendError> for DeliveryResult {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Retryable(reason) => DeliveryResult::Retryable(reason),
            SendError::Rejected(reason) => DeliveryResult::Dead(reason),
        }
    }
}

/// How the relay completes a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    Delivered,
    Discarded(String),
    Dead(String),
    RetryIn { delay: TimeDelta, error: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejection_is_dead_and_a_retryable_failure_is_retryable() {
        assert_eq!(
            DeliveryResult::from(SendError::Rejected("bad".into())),
            DeliveryResult::Dead("bad".into())
        );
        assert_eq!(
            DeliveryResult::from(SendError::Retryable("later".into())),
            DeliveryResult::Retryable("later".into())
        );
    }
}
