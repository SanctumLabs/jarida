use std::fmt::{Display, Formatter};
use thiserror::Error;

/// Where a Subscription is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubscriptionStatus {
    /// The Email Address has not been confirmed yet.
    Pending,
    /// The Subscriber has proved they own the Email Address.
    Confirmed,
    /// The Subscriber ended it themselves.
    Unsubscribed,
    /// An Admin ended it.
    Removed,
    /// Its Newsletter was Permanently Deleted.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not a subscription status")]
pub struct SubscriptionStatusError(String);

impl SubscriptionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubscriptionStatus::Pending => "pending",
            SubscriptionStatus::Confirmed => "confirmed",
            SubscriptionStatus::Unsubscribed => "unsubscribed",
            SubscriptionStatus::Removed => "removed",
            SubscriptionStatus::Closed => "closed",
        }
    }

    /// Whether this is one of the three final statuses a Subscription ends in.
    pub fn is_ended(&self) -> bool {
        matches!(self, Self::Unsubscribed | Self::Removed | Self::Closed)
    }
}

impl TryFrom<&str> for SubscriptionStatus {
    type Error = SubscriptionStatusError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "pending" => Ok(Self::Pending),
            "confirmed" => Ok(Self::Confirmed),
            "unsubscribed" => Ok(Self::Unsubscribed),
            "removed" => Ok(Self::Removed),
            "closed" => Ok(Self::Closed),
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
        for status in ALL {
            assert_eq!(SubscriptionStatus::try_from(status.as_str()), Ok(status));
        }
    }

    const ALL: [SubscriptionStatus; 5] = [
        SubscriptionStatus::Pending,
        SubscriptionStatus::Confirmed,
        SubscriptionStatus::Unsubscribed,
        SubscriptionStatus::Removed,
        SubscriptionStatus::Closed,
    ];

    #[test]
    fn ending_statuses_round_trip_as_text() {
        let texts: Vec<&str> = ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            texts,
            ["pending", "confirmed", "unsubscribed", "removed", "closed"]
        );
        for text in texts {
            assert_eq!(SubscriptionStatus::try_from(text).unwrap().as_str(), text);
        }
    }

    #[test]
    fn only_ending_statuses_are_ended() {
        let ended: Vec<bool> = ALL.iter().map(|s| s.is_ended()).collect();
        assert_eq!(ended, [false, false, true, true, true]);
    }

    #[test]
    fn unknown_strings_are_rejected() {
        assert!(SubscriptionStatus::try_from("active").is_err());
    }
}
