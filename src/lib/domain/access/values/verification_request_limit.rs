use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How many verification requests (sign-ups and resends alike) an Email Address can make within a
/// rolling period, so nobody can flood an address by signing up or asking for a resend over and
/// over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VerificationRequestLimit {
    requests: usize,
    period: TimeDelta,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VerificationRequestLimitError {
    #[error("verification request limit must allow at least one request")]
    NoRequests,

    #[error("verification request period must be at least one minute")]
    EmptyPeriod,
}

impl VerificationRequestLimit {
    pub fn new(requests: u32, period_minutes: u32) -> Result<Self, VerificationRequestLimitError> {
        if requests == 0 {
            return Err(VerificationRequestLimitError::NoRequests);
        }
        if period_minutes == 0 {
            return Err(VerificationRequestLimitError::EmptyPeriod);
        }
        Ok(Self {
            requests: requests as usize,
            period: TimeDelta::minutes(i64::from(period_minutes)),
        })
    }

    /// The start of the rolling period ending `now`: requests at or before it no longer count.
    pub fn period_start(&self, now: &DateTime<Utc>) -> DateTime<Utc> {
        *now - self.period
    }

    /// Whether an address that made `made` requests in the period may not make another.
    pub fn is_reached(&self, made: usize) -> bool {
        made >= self.requests
    }
}

#[cfg(test)]
mod tests {
    use super::{VerificationRequestLimit, VerificationRequestLimitError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    #[test]
    fn a_limit_must_allow_something() {
        assert_err_eq!(
            VerificationRequestLimit::new(0, 60),
            VerificationRequestLimitError::NoRequests
        );
        assert_err_eq!(
            VerificationRequestLimit::new(3, 0),
            VerificationRequestLimitError::EmptyPeriod
        );
    }

    #[test]
    fn the_fourth_request_in_a_period_of_three_is_refused() {
        let limit = VerificationRequestLimit::new(3, 60).unwrap();
        assert!(!limit.is_reached(2));
        assert!(limit.is_reached(3));
        assert!(limit.is_reached(4));
    }

    #[test]
    fn the_period_ends_now() {
        let limit = VerificationRequestLimit::new(3, 60).unwrap();
        let now = Utc::now();
        assert_eq!(limit.period_start(&now), now - TimeDelta::minutes(60));
    }
}
