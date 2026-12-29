//! The relay's retry schedule: exponential backoff with a cap and jitter.

use chrono::TimeDelta;
use uuid::Uuid;

const MAX_JITTER: f64 = 0.2;
/// Doubling past this many steps only overflows; the cap has long applied.
const MAX_DOUBLINGS: u32 = 40;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RetryScheduleError {
    #[error("the base delay must be positive and the cap at least the base")]
    InvalidDelays,
    #[error("a schedule needs at least one attempt")]
    NoAttempts,
    #[error(
        "the worst case of {worst_case_seconds} s reaches the key retention of {retention_seconds} s"
    )]
    ReachesKeyRetention {
        worst_case_seconds: i64,
        retention_seconds: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrySchedule {
    base: TimeDelta,
    cap: TimeDelta,
    max_attempts: u32,
    /// How much longer than its worst case a message may live before its idempotency key is
    /// forgotten.
    slack: TimeDelta,
}

impl RetrySchedule {
    /// Refuses a schedule whose worst case reaches `key_retention`, the time the email service
    /// remembers an Idempotency-Key. The worst case is every wait at +20 % jitter plus every
    /// attempt lasting `attempt_budget`, the longest one attempt can hold a message (its lease)
    /// before another relay may claim it again under the same key.
    pub fn new(
        base: TimeDelta,
        cap: TimeDelta,
        max_attempts: u32,
        attempt_budget: TimeDelta,
        key_retention: TimeDelta,
    ) -> Result<Self, RetryScheduleError> {
        if base <= TimeDelta::zero() || cap < base {
            return Err(RetryScheduleError::InvalidDelays);
        }
        if max_attempts == 0 {
            return Err(RetryScheduleError::NoAttempts);
        }
        let mut schedule = Self {
            base,
            cap,
            max_attempts,
            slack: TimeDelta::zero(),
        };
        let worst_case = schedule.worst_case_span() + attempt_budget * max_attempts as i32;
        if worst_case >= key_retention {
            return Err(RetryScheduleError::ReachesKeyRetention {
                worst_case_seconds: worst_case.num_seconds(),
                retention_seconds: key_retention.num_seconds(),
            });
        }
        schedule.slack = key_retention - worst_case;
        Ok(schedule)
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// The longest wait between two attempts; a throttle asking for longer waits this long.
    pub fn cap(&self) -> TimeDelta {
        self.cap
    }

    /// How old a message may be and still have a throttled attempt given back, when the
    /// throttle makes it wait `delay`: what the key retention leaves beyond the worst case, less
    /// the wait. A message older than this keeps the attempt, so its remaining attempts still end
    /// before the email service forgets its key. Zero or less refunds nothing.
    pub fn refund_window(&self, delay: TimeDelta) -> TimeDelta {
        self.slack - delay
    }

    /// The wait after failed attempt `attempt` (1-based): `min(base * 2^(attempt-1), cap)`
    /// moved by `jitter`, a fraction in [-0.2, 0.2]. Computed in milliseconds and rounded.
    pub fn delay_after(&self, attempt: u32, jitter: f64) -> TimeDelta {
        let doublings = attempt.saturating_sub(1).min(MAX_DOUBLINGS);
        let cap_ms = self.cap.num_milliseconds();
        let unjittered_ms = self
            .base
            .num_milliseconds()
            .saturating_mul(1_i64 << doublings)
            .min(cap_ms);
        let jittered_ms = (unjittered_ms as f64 * (1.0 + jitter)).round() as i64;
        TimeDelta::milliseconds(jittered_ms)
    }

    /// The longest a message can keep retrying: every wait with +20 % jitter.
    pub fn worst_case_span(&self) -> TimeDelta {
        (1..self.max_attempts)
            .map(|attempt| self.delay_after(attempt, MAX_JITTER))
            .fold(TimeDelta::zero(), |total, delay| total + delay)
    }
}

/// A jitter fraction, uniform in [-0.2, 0.2]. Taken from the random bits of a v4 UUID, since the
/// domain has no `rand`.
pub fn random_jitter() -> f64 {
    let bytes = Uuid::new_v4().into_bytes();
    // Bytes 0..6 are random in a v4 UUID; the version and variant bits sit further on.
    let bits = bytes[..6]
        .iter()
        .fold(0_u64, |acc, byte| (acc << 8) | u64::from(*byte));
    let unit = bits as f64 / ((1_u64 << 48) - 1) as f64;
    (unit * 2.0 - 1.0) * MAX_JITTER
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_schedule() -> RetrySchedule {
        RetrySchedule::new(
            TimeDelta::seconds(10),
            TimeDelta::hours(1),
            10,
            TimeDelta::seconds(120),
            TimeDelta::hours(24),
        )
        .unwrap()
    }

    #[test]
    fn delays_double_from_the_base_up_to_the_cap() {
        let s = default_schedule();
        assert_eq!(s.delay_after(1, 0.0), TimeDelta::seconds(10));
        assert_eq!(s.delay_after(2, 0.0), TimeDelta::seconds(20));
        assert_eq!(s.delay_after(9, 0.0), TimeDelta::seconds(2560));
        assert_eq!(s.delay_after(20, 0.0), TimeDelta::hours(1));
    }

    #[test]
    fn jitter_moves_the_delay_by_at_most_a_fifth() {
        assert_eq!(
            default_schedule().delay_after(1, 0.2),
            TimeDelta::seconds(12)
        );
        assert_eq!(
            default_schedule().delay_after(1, -0.2),
            TimeDelta::seconds(8)
        );
    }

    #[test]
    fn the_default_schedule_spans_under_two_hours() {
        assert!(default_schedule().worst_case_span() < TimeDelta::hours(2));
    }

    #[test]
    fn a_schedule_reaching_the_key_retention_is_refused() {
        assert!(
            RetrySchedule::new(
                TimeDelta::hours(1),
                TimeDelta::hours(1),
                30,
                TimeDelta::zero(),
                TimeDelta::hours(24)
            )
            .is_err()
        );
    }

    #[test]
    fn the_time_attempts_take_counts_towards_the_key_retention() {
        // 19 waits of at most 1.2 h fit in 24 h on their own…
        let schedule = |budget| {
            RetrySchedule::new(
                TimeDelta::hours(1),
                TimeDelta::hours(1),
                20,
                budget,
                TimeDelta::hours(24),
            )
        };
        assert!(schedule(TimeDelta::zero()).is_ok());
        // …but not with 20 attempts that may each hold the message for 10 minutes.
        assert!(schedule(TimeDelta::minutes(10)).is_err());
    }

    #[test]
    fn random_jitter_stays_within_a_fifth() {
        for _ in 0..1000 {
            assert!((-0.2..=0.2).contains(&random_jitter()));
        }
    }

    #[test]
    fn the_refund_window_is_the_retention_left_beyond_the_worst_case_less_the_wait() {
        let s = default_schedule();
        let worst_case = s.worst_case_span() + TimeDelta::seconds(120) * 10;
        assert_eq!(
            s.refund_window(TimeDelta::minutes(5)),
            TimeDelta::hours(24) - worst_case - TimeDelta::minutes(5)
        );
    }
}
