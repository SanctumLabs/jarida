use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How long a Deleted Newsletter can be restored, counted from its deletion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RestoreWindow(TimeDelta);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("restore window must be at least one day")]
pub struct RestoreWindowError;

impl RestoreWindow {
    pub fn from_days(days: u32) -> Result<Self, RestoreWindowError> {
        if days == 0 {
            return Err(RestoreWindowError);
        }
        Ok(Self(TimeDelta::days(i64::from(days))))
    }

    /// The moment the window that opened at `deleted_at` closes. A window too long to close
    /// before the end of representable time never closes.
    pub fn closes_at(&self, deleted_at: &DateTime<Utc>) -> DateTime<Utc> {
        deleted_at
            .checked_add_signed(self.0)
            .unwrap_or(DateTime::<Utc>::MAX_UTC)
    }

    /// The moment before which a deletion is old enough that its window has closed at `now`.
    pub fn purgeable_before(&self, now: &DateTime<Utc>) -> DateTime<Utc> {
        now.checked_sub_signed(self.0)
            .unwrap_or(DateTime::<Utc>::MIN_UTC)
    }
}

#[cfg(test)]
mod tests {
    use super::RestoreWindow;
    use chrono::{TimeDelta, Utc};
    use claims::{assert_err, assert_ok};

    #[test]
    fn zero_days_is_refused() {
        assert_err!(RestoreWindow::from_days(0));
    }

    #[test]
    fn closes_thirty_days_after_deletion() {
        let window = assert_ok!(RestoreWindow::from_days(30));
        let deleted_at = Utc::now();

        assert_eq!(
            window.closes_at(&deleted_at),
            deleted_at + TimeDelta::days(30)
        );
    }

    #[test]
    fn deletions_older_than_the_window_are_purgeable() {
        let window = assert_ok!(RestoreWindow::from_days(30));
        let now = Utc::now();

        assert_eq!(window.purgeable_before(&now), now - TimeDelta::days(30));
    }

    #[test]
    fn the_longest_window_never_overflows() {
        let window = assert_ok!(RestoreWindow::from_days(u32::MAX));
        let _ = window.closes_at(&chrono::DateTime::<Utc>::MAX_UTC);
        let _ = window.purgeable_before(&chrono::DateTime::<Utc>::MIN_UTC);
    }
}
