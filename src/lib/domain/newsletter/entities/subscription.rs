use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use chrono::{DateTime, Utc};
use std::fmt::{Display, Formatter};
use thiserror::Error;

/// A [`Subscriber`]'s standing request to receive one Newsletter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Subscription {
    id: SubscriptionId,
    subscriber: Subscriber,
    newsletter_id: NewsletterId,
    status: SubscriptionStatus,
    subscribed_at: DateTime<Utc>,
    /// When the latest Confirmation Request was sent. The Confirmation Window counts from here.
    confirmation_requested_at: DateTime<Utc>,
    /// When it Ended. Set exactly when the status is an ending one.
    ended_at: Option<DateTime<Utc>>,
}

/// Why [`Subscription::confirm`] refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfirmRefused {
    /// The Subscription is Expired.
    #[error("the subscription expired at {expired_at} before it was confirmed")]
    Expired { expired_at: DateTime<Utc> },
    /// The Subscription has Ended.
    #[error("the subscription has ended")]
    Ended,
}

/// The Subscription is Expired. What [`ConfirmError::Expired`] carries, built by the service from
/// [`ConfirmRefused::Expired`].
///
/// [`ConfirmError::Expired`]: crate::domain::newsletter::ports::dto::confirm_request::ConfirmError::Expired
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("the subscription expired at {expired_at} before it was confirmed")]
pub struct SubscriptionExpired {
    pub expired_at: DateTime<Utc>,
}

/// Why [`Subscription::end`] refused: the Subscription has already Ended (or the status given is
/// not an ending one). Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the subscription has already ended")]
pub struct AlreadyEnded;

impl Display for Subscription {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "id={} | newsletter_id={} | name={} | email={} | status={}",
            self.id.as_uuid(),
            self.newsletter_id.as_uuid(),
            self.subscriber.name(),
            self.subscriber.email(),
            self.status
        )
    }
}

impl Subscription {
    /// What Subscribing produces: a Pending Subscription for `subscriber` to the Newsletter
    /// `newsletter_id`, subscribed now, whose first Confirmation Request goes out now too.
    pub fn pending(subscriber: Subscriber, newsletter_id: NewsletterId) -> Self {
        let now = Utc::now();
        Self::restore(
            SubscriptionId::new(),
            subscriber,
            newsletter_id,
            SubscriptionStatus::Pending,
            now,
            now,
            None,
        )
    }

    /// A Subscription that already exists, rebuilt from storage.
    pub fn restore(
        id: SubscriptionId,
        subscriber: Subscriber,
        newsletter_id: NewsletterId,
        status: SubscriptionStatus,
        subscribed_at: DateTime<Utc>,
        confirmation_requested_at: DateTime<Utc>,
        ended_at: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            id,
            subscriber,
            newsletter_id,
            status,
            subscribed_at,
            confirmation_requested_at,
            ended_at,
        }
    }

    /// Subscribing again while Pending: another Confirmation Request goes out now, and the
    /// Confirmation Window restarts from it. Subscribed At is unchanged.
    pub fn request_confirmation_again(&mut self) {
        self.confirmation_requested_at = Utc::now();
    }

    /// Whether this is a Pending Subscription whose Confirmation Window, counted from the latest
    /// Confirmation Request, has passed at `now`. A Confirmed Subscription never expires.
    pub fn is_expired(&self, now: &DateTime<Utc>, window: &ConfirmationWindow) -> bool {
        self.status == SubscriptionStatus::Pending
            && *now >= window.closes_at(&self.confirmation_requested_at)
    }

    /// Whether this is its Subscriber's Current Subscription at `now`: Confirmed, or Pending and
    /// not yet Expired. An Ended Subscription is never Current.
    pub fn is_current(&self, now: &DateTime<Utc>, window: &ConfirmationWindow) -> bool {
        !self.status.is_ended() && !self.is_expired(now, window)
    }

    /// End the Subscription at `now` with `status`, which must be an ending one (Unsubscribed,
    /// Removed or Closed). Endings are final.
    ///
    /// # Errors
    ///
    /// - [AlreadyEnded] if the Subscription has already Ended, or `status` is not an ending
    ///   status. Nothing changes.
    pub fn end(
        &mut self,
        status: SubscriptionStatus,
        now: DateTime<Utc>,
    ) -> Result<(), AlreadyEnded> {
        if self.status.is_ended() || !status.is_ended() {
            return Err(AlreadyEnded);
        }
        self.status = status;
        self.ended_at = Some(now);
        Ok(())
    }

    /// Confirm at `now`: the Subscriber has proved they own the Email Address, so the
    /// Subscription is Confirmed. Confirming a Confirmed Subscription changes nothing.
    ///
    /// # Errors
    ///
    /// - [ConfirmRefused::Ended] if the Subscription has Ended.
    /// - [ConfirmRefused::Expired] if the Subscription is Expired at `now`. It stays Pending.
    pub fn confirm(
        &mut self,
        now: &DateTime<Utc>,
        window: &ConfirmationWindow,
    ) -> Result<(), ConfirmRefused> {
        if self.status.is_ended() {
            return Err(ConfirmRefused::Ended);
        }
        if self.is_expired(now, window) {
            return Err(ConfirmRefused::Expired {
                expired_at: window.closes_at(&self.confirmation_requested_at),
            });
        }
        self.status = SubscriptionStatus::Confirmed;
        Ok(())
    }

    pub fn id(&self) -> &SubscriptionId {
        &self.id
    }

    pub fn subscriber(&self) -> &Subscriber {
        &self.subscriber
    }

    /// The Newsletter this Subscription is to.
    pub fn newsletter_id(&self) -> &NewsletterId {
        &self.newsletter_id
    }

    pub fn status(&self) -> SubscriptionStatus {
        self.status
    }

    pub fn subscribed_at(&self) -> &DateTime<Utc> {
        &self.subscribed_at
    }

    pub fn confirmation_requested_at(&self) -> &DateTime<Utc> {
        &self.confirmation_requested_at
    }

    /// When the Subscription Ended, if it has.
    pub fn ended_at(&self) -> Option<&DateTime<Utc>> {
        self.ended_at.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{AlreadyEnded, ConfirmRefused, Subscription};
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_err_eq, assert_ok};

    fn window() -> ConfirmationWindow {
        ConfirmationWindow::from_hours(24).unwrap()
    }

    fn subscribed_at(status: SubscriptionStatus, at: DateTime<Utc>) -> Subscription {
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
            None,
        )
    }

    const ENDINGS: [SubscriptionStatus; 3] = [
        SubscriptionStatus::Unsubscribed,
        SubscriptionStatus::Removed,
        SubscriptionStatus::Closed,
    ];

    #[test]
    fn confirming_a_pending_subscription_makes_it_confirmed() {
        let now = Utc::now();
        let mut subscription = subscribed_at(SubscriptionStatus::Pending, now);

        assert_ok!(subscription.confirm(&now, &window()));

        assert_eq!(subscription.status(), SubscriptionStatus::Confirmed);
    }

    #[test]
    fn confirming_twice_changes_nothing() {
        let now = Utc::now();
        let mut subscription = subscribed_at(SubscriptionStatus::Pending, now);
        assert_ok!(subscription.confirm(&now, &window()));
        let confirmed = subscription.clone();

        assert_ok!(subscription.confirm(&(now + TimeDelta::days(30)), &window()));

        assert_eq!(subscription, confirmed);
    }

    #[test]
    fn a_pending_subscription_expires_when_its_confirmation_window_closes() {
        let subscribed = Utc::now();
        let subscription = subscribed_at(SubscriptionStatus::Pending, subscribed);
        let closes = subscribed + TimeDelta::hours(24);

        assert!(!subscription.is_expired(&(closes - TimeDelta::seconds(1)), &window()));
        assert!(subscription.is_current(&(closes - TimeDelta::seconds(1)), &window()));
        assert!(subscription.is_expired(&closes, &window()));
        assert!(!subscription.is_current(&closes, &window()));
    }

    #[test]
    fn requesting_confirmation_again_restarts_the_window_but_not_subscribed_at() {
        let subscribed = Utc::now() - TimeDelta::hours(23);
        let mut subscription = subscribed_at(SubscriptionStatus::Pending, subscribed);

        subscription.request_confirmation_again();

        let in_25_hours = subscribed + TimeDelta::hours(25);
        assert!(!subscription.is_expired(&in_25_hours, &window()));
        assert_eq!(*subscription.subscribed_at(), subscribed);
    }

    #[test]
    fn a_confirmed_subscription_never_expires() {
        let subscription = subscribed_at(
            SubscriptionStatus::Confirmed,
            Utc::now() - TimeDelta::days(365),
        );

        assert!(!subscription.is_expired(&Utc::now(), &window()));
        assert!(subscription.is_current(&Utc::now(), &window()));
    }

    #[test]
    fn an_expired_subscription_cannot_be_confirmed() {
        let subscribed = Utc::now() - TimeDelta::hours(25);
        let mut subscription = subscribed_at(SubscriptionStatus::Pending, subscribed);

        assert_err_eq!(
            subscription.confirm(&Utc::now(), &window()),
            ConfirmRefused::Expired {
                expired_at: subscribed + TimeDelta::hours(24)
            }
        );
        assert_eq!(subscription.status(), SubscriptionStatus::Pending);
    }

    #[test]
    fn ending_sets_the_status_and_ended_at() {
        for ending in ENDINGS {
            for from in [SubscriptionStatus::Pending, SubscriptionStatus::Confirmed] {
                let now = Utc::now();
                let mut subscription = subscribed_at(from, now - TimeDelta::days(1));
                assert_eq!(subscription.ended_at(), None);

                assert_ok!(subscription.end(ending, now));

                assert_eq!(subscription.status(), ending);
                assert_eq!(subscription.ended_at(), Some(&now));
            }
        }
    }

    #[test]
    fn ending_twice_is_already_ended() {
        let now = Utc::now();
        let mut subscription = subscribed_at(SubscriptionStatus::Confirmed, now);
        assert_ok!(subscription.end(SubscriptionStatus::Unsubscribed, now));

        assert_err_eq!(
            subscription.end(SubscriptionStatus::Removed, now + TimeDelta::hours(1)),
            AlreadyEnded
        );

        assert_eq!(subscription.status(), SubscriptionStatus::Unsubscribed);
        assert_eq!(subscription.ended_at(), Some(&now));
    }

    #[test]
    fn ending_with_pending_is_refused() {
        for status in [SubscriptionStatus::Pending, SubscriptionStatus::Confirmed] {
            let mut subscription = subscribed_at(SubscriptionStatus::Pending, Utc::now());
            let before = subscription.clone();

            assert_err_eq!(subscription.end(status, Utc::now()), AlreadyEnded);

            assert_eq!(subscription, before);
        }
    }

    #[test]
    fn an_ended_subscription_is_not_current() {
        for ending in ENDINGS {
            let now = Utc::now();
            let subscription = subscribed_at(ending, now);

            assert!(!subscription.is_expired(&now, &window()));
            assert!(!subscription.is_current(&now, &window()));
        }
    }

    #[test]
    fn confirming_an_ended_subscription_is_refused() {
        for ending in ENDINGS {
            let now = Utc::now();
            let mut subscription = subscribed_at(ending, now);

            assert_err_eq!(subscription.confirm(&now, &window()), ConfirmRefused::Ended);

            assert_eq!(subscription.status(), ending);
        }
    }
}
