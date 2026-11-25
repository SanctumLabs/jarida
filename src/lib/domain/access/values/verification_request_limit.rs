use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

const MAX_PERIOD_MINUTES: u32 = 1440;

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

    #[error("verification request period must be at most 1440 minutes")]
    PeriodTooLong,
}

impl VerificationRequestLimit {
    pub fn new(requests: u32, period_minutes: u32) -> Result<Self, VerificationRequestLimitError> {
        if requests == 0 {
            return Err(VerificationRequestLimitError::NoRequests);
        }
        if period_minutes == 0 {
            return Err(VerificationRequestLimitError::EmptyPeriod);
        }
        if period_minutes > MAX_PERIOD_MINUTES {
            return Err(VerificationRequestLimitError::PeriodTooLong);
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

    /// How many requests an address may make within the period.
    pub fn requests(&self) -> usize {
        self.requests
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
    fn the_period_is_at_most_a_day() {
        assert!(VerificationRequestLimit::new(3, 1440).is_ok());
        assert_err_eq!(
            VerificationRequestLimit::new(3, 1441),
            VerificationRequestLimitError::PeriodTooLong
        );
    }

    #[test]
    fn it_allows_the_requests_it_was_given() {
        assert_eq!(VerificationRequestLimit::new(3, 60).unwrap().requests(), 3);
    }

    #[test]
    fn the_period_ends_now() {
        let limit = VerificationRequestLimit::new(3, 60).unwrap();
        let now = Utc::now();
        assert_eq!(limit.period_start(&now), now - TimeDelta::minutes(60));
    }
}
