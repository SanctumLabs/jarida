use std::fmt::{Display, Formatter};
use thiserror::Error;

/// Where a Subscription is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubscriptionStatus {
    /// The Email Address has not been confirmed yet.
    Pending,
    /// The Subscriber has proved they own the Email Address.
    Confirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not a subscription status")]
pub struct SubscriptionStatusError(String);

impl SubscriptionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubscriptionStatus::Pending => "pending",
            SubscriptionStatus::Confirmed => "confirmed",
        }
    }
}

impl TryFrom<&str> for SubscriptionStatus {
    type Error = SubscriptionStatusError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "pending" => Ok(Self::Pending),
            "confirmed" => Ok(Self::Confirmed),
            other => Err(SubscriptionStatusError(other.to_string())),
        }
    }
}

impl Display for SubscriptionStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::SubscriptionStatus;

    #[test]
    fn round_trips_through_its_string_form() {
        for status in [SubscriptionStatus::Pending, SubscriptionStatus::Confirmed] {
            assert_eq!(SubscriptionStatus::try_from(status.as_str()), Ok(status));
        }
    }

    #[test]
    fn unknown_strings_are_rejected() {
        assert!(SubscriptionStatus::try_from("active").is_err());
    }
}
