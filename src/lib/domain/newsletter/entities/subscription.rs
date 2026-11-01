use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use chrono::{DateTime, Utc};
use std::fmt::{Display, Formatter};

/// A [`Subscriber`]'s standing request to receive the Newsletter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Subscription {
    id: SubscriptionId,
    subscriber: Subscriber,
    status: SubscriptionStatus,
    subscribed_at: DateTime<Utc>,
}

impl Display for Subscription {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} | {} | {} | {}",
            self.id.as_uuid(),
            self.subscriber.name(),
            self.subscriber.email(),
            self.status
        )
    }
}

impl Subscription {
    /// What Subscribing produces: a Pending Subscription for `subscriber`, subscribed now.
    pub fn pending(subscriber: Subscriber) -> Self {
        Self::restore(
            SubscriptionId::new(),
            subscriber,
            SubscriptionStatus::Pending,
            Utc::now(),
        )
    }

    /// A Subscription that already exists, rebuilt from storage.
    pub fn restore(
        id: SubscriptionId,
        subscriber: Subscriber,
        status: SubscriptionStatus,
        subscribed_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            subscriber,
            status,
            subscribed_at,
        }
    }

    /// Confirm: the Subscriber has proved they own the Email Address, so the Subscription is
    /// Confirmed. Confirming a Confirmed Subscription changes nothing.
    pub fn confirm(&mut self) {
        self.status = SubscriptionStatus::Confirmed;
    }

    pub fn id(&self) -> &SubscriptionId {
        &self.id
    }

    pub fn subscriber(&self) -> &Subscriber {
        &self.subscriber
    }

    pub fn status(&self) -> SubscriptionStatus {
        self.status
    }

    pub fn subscribed_at(&self) -> &DateTime<Utc> {
        &self.subscribed_at
    }
}

#[cfg(test)]
mod tests {
    use super::Subscription;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;

    fn pending() -> Subscription {
        Subscription::pending(Subscriber::new(
            SubscriberName::new("le guin").unwrap(),
            EmailAddress::new("ursula@example.com").unwrap(),
        ))
    }

    #[test]
    fn confirming_a_pending_subscription_makes_it_confirmed() {
        let mut subscription = pending();

        subscription.confirm();

        assert_eq!(subscription.status(), SubscriptionStatus::Confirmed);
    }

    #[test]
    fn confirming_twice_changes_nothing() {
        let mut subscription = pending();
        subscription.confirm();
        let confirmed = subscription.clone();

        subscription.confirm();

        assert_eq!(subscription, confirmed);
    }
}
