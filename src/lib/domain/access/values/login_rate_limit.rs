use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How many failed logins an Email Address can have within a rolling period before further
/// attempts are refused, so nobody can guess a password by trying over and over. An attempt
/// whose password is still being checked counts as a failure until it succeeds, so a burst of
/// simultaneous attempts gets no more guesses than the same attempts one after another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoginRateLimit {
    failures: usize,
    period: TimeDelta,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LoginRateLimitError {
    #[error("login rate limit must allow at least one failure")]
    NoFailures,

    #[error("login rate limit period must be at least one minute")]
    EmptyPeriod,
}

impl LoginRateLimit {
    pub fn new(failures: u32, period_minutes: u32) -> Result<Self, LoginRateLimitError> {
        if failures == 0 {
            return Err(LoginRateLimitError::NoFailures);
        }
        if period_minutes == 0 {
            return Err(LoginRateLimitError::EmptyPeriod);
        }
        Ok(Self {
            failures: failures as usize,
            period: TimeDelta::minutes(i64::from(period_minutes)),
        })
    }

    /// The start of the rolling period ending `now`: failures at or before it no longer count.
    pub fn period_start(&self, now: &DateTime<Utc>) -> DateTime<Utc> {
        *now - self.period
    }

    /// When another login may be attempted, given when the earlier ones failed (`failures`,
    /// oldest first): `None` if one may be attempted `now`, or else the moment enough of those in
    /// the period have left it.
    pub fn next_allowed_at(
        &self,
        failures: &[DateTime<Utc>],
        now: &DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let period_start = self.period_start(now);
        let in_period: Vec<_> = failures.iter().filter(|at| **at > period_start).collect();
        if in_period.len() < self.failures {
            return None;
        }
        // Once this one leaves the period, fewer than `failures` remain in it.
        Some(*in_period[in_period.len() - self.failures] + self.period)
    }
}

#[cfg(test)]
mod tests {
    use super::{LoginRateLimit, LoginRateLimitError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    #[test]
    fn five_failures_in_fifteen_minutes_blocks_until_the_oldest_leaves() {
        let limit = LoginRateLimit::new(5, 15).unwrap();
        let now = Utc::now();
        let failures: Vec<_> = (6..=10)
            .rev()
            .map(|m| now - TimeDelta::minutes(m))
            .collect();

        assert_eq!(
            limit.next_allowed_at(&failures, &now),
            Some(now - TimeDelta::minutes(10) + TimeDelta::minutes(15))
        );
    }

    #[test]
    fn four_failures_are_allowed() {
        let limit = LoginRateLimit::new(5, 15).unwrap();
        let now = Utc::now();
        let failures: Vec<_> = (6..=9).rev().map(|m| now - TimeDelta::minutes(m)).collect();

        assert_eq!(limit.next_allowed_at(&failures, &now), None);
    }

    #[test]
    fn failures_older_than_the_period_do_not_count() {
        let limit = LoginRateLimit::new(2, 15).unwrap();
        let now = Utc::now();
        let failures = [now - TimeDelta::minutes(20), now - TimeDelta::minutes(1)];

        assert_eq!(limit.next_allowed_at(&failures, &now), None);
        assert_eq!(limit.period_start(&now), now - TimeDelta::minutes(15));
    }

    #[test]
    fn zero_is_refused() {
        assert_err_eq!(LoginRateLimit::new(0, 15), LoginRateLimitError::NoFailures);
        assert_err_eq!(LoginRateLimit::new(5, 0), LoginRateLimitError::EmptyPeriod);
    }
}
