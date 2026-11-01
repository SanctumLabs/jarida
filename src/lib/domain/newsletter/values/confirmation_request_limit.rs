use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How many Confirmation Requests a Subscriber can be sent within a rolling period, so nobody can
/// flood an Email Address by Subscribing over and over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConfirmationRequestLimit {
    requests: usize,
    period: TimeDelta,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfirmationRequestLimitError {
    #[error("confirmation request limit must allow at least one request")]
    NoRequests,

    #[error("confirmation request period must be at least one minute")]
    EmptyPeriod,
}

impl ConfirmationRequestLimit {
    pub fn new(requests: u32, period_minutes: u32) -> Result<Self, ConfirmationRequestLimitError> {
        if requests == 0 {
            return Err(ConfirmationRequestLimitError::NoRequests);
        }
        if period_minutes == 0 {
            return Err(ConfirmationRequestLimitError::EmptyPeriod);
        }
        Ok(Self {
            requests: requests as usize,
            period: TimeDelta::minutes(i64::from(period_minutes)),
        })
    }

    /// When another Confirmation Request may be sent, given when the earlier ones were `sent`
    /// (oldest first): `None` if one may be sent `now`, or else the moment enough of those in the
    /// period have left it.
    pub fn next_allowed_at(
        &self,
        sent: &[DateTime<Utc>],
        now: &DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let period_start = *now - self.period;
        let in_period: Vec<_> = sent.iter().filter(|at| **at > period_start).collect();
        if in_period.len() < self.requests {
            return None;
        }
        // Once this one leaves the period, fewer than `requests` remain in it.
        Some(*in_period[in_period.len() - self.requests] + self.period)
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfirmationRequestLimit, ConfirmationRequestLimitError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    fn three_per_hour() -> ConfirmationRequestLimit {
        ConfirmationRequestLimit::new(3, 60).unwrap()
    }

    #[test]
    fn a_limit_must_allow_something() {
        assert_err_eq!(
            ConfirmationRequestLimit::new(0, 60),
            ConfirmationRequestLimitError::NoRequests
        );
        assert_err_eq!(
            ConfirmationRequestLimit::new(3, 0),
            ConfirmationRequestLimitError::EmptyPeriod
        );
    }

    #[test]
    fn requests_below_the_limit_are_allowed() {
        let now = Utc::now();
        let sent = [now - TimeDelta::minutes(10), now - TimeDelta::minutes(5)];

        assert_eq!(three_per_hour().next_allowed_at(&sent, &now), None);
    }

    #[test]
    fn at_the_limit_the_next_request_waits_for_the_oldest_to_leave_the_period() {
        let now = Utc::now();
        let oldest = now - TimeDelta::minutes(50);
        let sent = [
            oldest,
            now - TimeDelta::minutes(20),
            now - TimeDelta::minutes(1),
        ];

        assert_eq!(
            three_per_hour().next_allowed_at(&sent, &now),
            Some(oldest + TimeDelta::hours(1))
        );
    }

    #[test]
    fn requests_older_than_the_period_do_not_count() {
        let now = Utc::now();
        let sent = [
            now - TimeDelta::hours(3),
            now - TimeDelta::hours(1),
            now - TimeDelta::minutes(20),
            now - TimeDelta::minutes(1),
        ];

        assert_eq!(three_per_hour().next_allowed_at(&sent, &now), None);
    }

    #[test]
    fn over_the_limit_enough_requests_must_leave_to_drop_below_it() {
        let now = Utc::now();
        let second = now - TimeDelta::minutes(40);
        let sent = [
            now - TimeDelta::minutes(50),
            second,
            now - TimeDelta::minutes(20),
            now - TimeDelta::minutes(1),
        ];

        assert_eq!(
            three_per_hour().next_allowed_at(&sent, &now),
            Some(second + TimeDelta::hours(1))
        );
    }
}
