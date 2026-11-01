use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How long a Pending Subscription can wait to be Confirmed, counted from its Subscribed At.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfirmationWindow(TimeDelta);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("confirmation window must be at least one hour")]
pub struct ConfirmationWindowError;

impl ConfirmationWindow {
    pub fn from_hours(hours: u32) -> Result<Self, ConfirmationWindowError> {
        if hours == 0 {
            return Err(ConfirmationWindowError);
        }
        Ok(Self(TimeDelta::hours(i64::from(hours))))
    }

    /// The moment the window that opened at `subscribed_at` closes. A window too long to close
    /// before the end of representable time never closes.
    pub fn closes_at(&self, subscribed_at: &DateTime<Utc>) -> DateTime<Utc> {
        subscribed_at
            .checked_add_signed(self.0)
            .unwrap_or(DateTime::<Utc>::MAX_UTC)
    }
}

#[cfg(test)]
mod tests {
    use super::ConfirmationWindow;
    use chrono::{TimeDelta, Utc};
    use claims::{assert_err, assert_ok};

    #[test]
    fn an_empty_window_is_rejected() {
        assert_err!(ConfirmationWindow::from_hours(0));
    }

    #[test]
    fn the_window_closes_its_length_after_subscribed_at() {
        let window = assert_ok!(ConfirmationWindow::from_hours(24));
        let subscribed_at = Utc::now();

        assert_eq!(
            window.closes_at(&subscribed_at),
            subscribed_at + TimeDelta::hours(24)
        );
    }

    #[test]
    fn the_longest_window_never_overflows() {
        let window = assert_ok!(ConfirmationWindow::from_hours(u32::MAX));
        let _ = window.closes_at(&chrono::DateTime::<Utc>::MAX_UTC);
    }
}
