use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A Subscription's Subscription Status as an Admin sees it: the stored status, with a Pending
/// Subscription whose Confirmation Window has passed shown as Expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdminSubscriptionStatus {
    Pending,
    Expired,
    Confirmed,
    Unsubscribed,
    Removed,
    Closed,
}

impl AdminSubscriptionStatus {
    /// The status of `subscription` at `now`.
    pub fn of(
        subscription: &Subscription,
        now: &DateTime<Utc>,
        window: &ConfirmationWindow,
    ) -> Self {
        if subscription.is_expired(now, window) {
            return Self::Expired;
        }
        match subscription.status() {
            SubscriptionStatus::Pending => Self::Pending,
            SubscriptionStatus::Confirmed => Self::Confirmed,
            SubscriptionStatus::Unsubscribed => Self::Unsubscribed,
            SubscriptionStatus::Removed => Self::Removed,
            SubscriptionStatus::Closed => Self::Closed,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Expired => "expired",
            Self::Confirmed => "confirmed",
            Self::Unsubscribed => "unsubscribed",
            Self::Removed => "removed",
            Self::Closed => "closed",
        }
    }
}

/// What an Admin Lookup or a Removal shows of a Subscription. No Subscriber Name and no other
/// Newsletters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminSubscription {
    pub subscription_id: SubscriptionId,
    pub status: AdminSubscriptionStatus,
    pub subscribed_at: DateTime<Utc>,
    /// When it Ended, if it has.
    pub ended_at: Option<DateTime<Utc>>,
}

impl AdminSubscription {
    /// `subscription` as an Admin sees it at `now`.
    pub fn of(
        subscription: &Subscription,
        now: &DateTime<Utc>,
        window: &ConfirmationWindow,
    ) -> Self {
        Self {
            subscription_id: *subscription.id(),
            status: AdminSubscriptionStatus::of(subscription, now, window),
            subscribed_at: *subscription.subscribed_at(),
            ended_at: subscription.ended_at().copied(),
        }
    }
}

#[derive(Debug, Error)]
pub enum LookupError {
    /// The caller's role may not manage Newsletters.
    #[error("only admins can look up subscriptions")]
    Forbidden,

    /// The Newsletter does not exist or was purged, the Email Address is unknown, or its
    /// Subscriber has no Subscription to the Newsletter. All alike, so a lookup reveals nothing
    /// about other Newsletters.
    #[error("no subscription found")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RemoveError {
    /// The caller's role may not manage Newsletters.
    #[error("only admins can remove subscriptions")]
    Forbidden,

    /// The Newsletter does not exist or was purged, or the Subscription does not exist or is to
    /// another Newsletter.
    #[error("no such subscription to this newsletter")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[cfg(test)]
mod tests {
    use super::AdminSubscriptionStatus;
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use chrono::{TimeDelta, Utc};

    fn requested_hours_ago(status: SubscriptionStatus, hours: i64) -> Subscription {
        let at = Utc::now() - TimeDelta::hours(hours);
        let ended_at = status.is_ended().then_some(at);
        Subscription::restore(
            SubscriptionId::new(),
            Subscriber::new(
                SubscriberName::new("le guin").unwrap(),
                EmailAddress::new("ursula@example.com").unwrap(),
            ),
            NewsletterId::new(),
            status,
            at,
            at,
            ended_at,
        )
    }

    #[test]
    fn a_pending_subscription_past_its_window_is_expired() {
        let window = ConfirmationWindow::from_hours(24).unwrap();
        let now = Utc::now();
        let cases = [
            (SubscriptionStatus::Pending, 23, "pending"),
            (SubscriptionStatus::Pending, 25, "expired"),
            (SubscriptionStatus::Confirmed, 25, "confirmed"),
            (SubscriptionStatus::Unsubscribed, 25, "unsubscribed"),
            (SubscriptionStatus::Removed, 25, "removed"),
            (SubscriptionStatus::Closed, 25, "closed"),
        ];
        for (status, hours, expected) in cases {
            let subscription = requested_hours_ago(status, hours);

            let shown = AdminSubscriptionStatus::of(&subscription, &now, &window);

            assert_eq!(shown.as_str(), expected);
        }
    }
}
