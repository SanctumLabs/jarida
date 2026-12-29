use chrono::TimeDelta;

/// A failed send. The text never includes a response body, an address or a token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("retryable send failure: {0}")]
    Retryable(String),
    #[error("send rejected: {0}")]
    Rejected(String),
    /// The email service is rate limiting us and asked us to wait `retry_after`. Not the
    /// message's fault, so on the bulk lane it costs no attempt.
    #[error("throttled; retry after {} s", retry_after.num_seconds())]
    Throttled { retry_after: TimeDelta },
}

/// What a delivery handler decided about one claimed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryResult {
    Delivered,
    Discarded(String),
    Dead(String),
    Retryable(String),
    /// The email service asked us to wait `retry_after` before sending again.
    Throttled {
        retry_after: TimeDelta,
    },
}

impl From<SendError> for DeliveryResult {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Retryable(reason) => DeliveryResult::Retryable(reason),
            SendError::Rejected(reason) => DeliveryResult::Dead(reason),
            SendError::Throttled { retry_after } => DeliveryResult::Throttled { retry_after },
        }
    }
}

/// How the relay completes a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    Delivered,
    Discarded(String),
    Dead(String),
    RetryIn {
        delay: TimeDelta,
        error: String,
    },
    /// Retry after `delay`, giving back the attempt the claim took, but only while the message
    /// is younger than `refund_window`: past it, the refunded attempts could carry the message
    /// beyond the email service's idempotency-key retention.
    Throttled {
        delay: TimeDelta,
        error: String,
        refund_window: TimeDelta,
    },
    /// The lane was told to stop before it tried this message: it is due again at once, with the
    /// attempt its claim took given back.
    Released,
}

/// Where an outbox message stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageStatus {
    Pending,
    Delivered,
    Discarded,
    Dead,
}

impl MessageStatus {
    pub const ALL: [Self; 4] = [Self::Pending, Self::Delivered, Self::Discarded, Self::Dead];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Delivered => "delivered",
            Self::Discarded => "discarded",
            Self::Dead => "dead",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == value)
    }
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
