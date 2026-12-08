//! Retry policy: which failures are safe to retry, and how long to wait between attempts.
use super::error::HttpError;
use std::time::Duration;

/// How a client retries failed requests.
///
/// `budget_ratio` and `budget_capacity` size the retry budget, which limits how many retries
/// the client may make relative to its first attempts. `budget_min_retries_per_second` is the
/// floor: the budget also refills at that rate, so a quiet client can still retry.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Total attempts, including the first. Zero is treated as one.
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub budget_ratio: f64,
    pub budget_capacity: u32,
    pub budget_min_retries_per_second: f64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(2),
            budget_ratio: 0.2,
            budget_capacity: 10,
            budget_min_retries_per_second: 1.0,
        }
    }
}

/// What went wrong with an attempt, as far as the retry decision is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// The request never got through.
    Connection,
    /// The outcome is unknown: the request may have been processed.
    Timeout,
    Status(u16),
}

impl Failure {
    /// The retry-relevant view of `error`, or `None` for errors that no retry can fix.
    pub(super) fn of(error: &HttpError) -> Option<Self> {
        match error {
            HttpError::Connection => Some(Self::Connection),
            HttpError::Timeout => Some(Self::Timeout),
            HttpError::Status { status, .. } => Some(Self::Status(*status)),
            HttpError::Decode
            | HttpError::ResponseTooLarge
            | HttpError::InvalidRequest { .. }
            | HttpError::CircuitOpen => None,
        }
    }
}

/// Whether a failed attempt may be retried.
///
/// A request that certainly was not processed (a connection failure, or a 429) is always safe to
/// repeat. Any other retryable failure, a 503 included, may have been processed (a proxy can
/// answer 503 after the upstream received the request), so it is only repeated when repeating
/// cannot do harm: an idempotent method, or a request carrying an idempotency key.
pub(super) fn should_retry(
    idempotent_method: bool,
    has_idempotency_key: bool,
    failure: &Failure,
) -> bool {
    let safe_to_repeat = idempotent_method || has_idempotency_key;
    match failure {
        Failure::Connection | Failure::Status(429) => true,
        Failure::Timeout | Failure::Status(500 | 502 | 503 | 504) => safe_to_repeat,
        Failure::Status(_) => false,
    }
}

/// Full jitter: a random delay between zero and `min(max_delay, base_delay * 2^(attempt - 1))`.
pub(super) fn backoff(policy: &RetryPolicy, attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1);
    let ceiling = policy
        .base_delay
        .saturating_mul(2u32.saturating_pow(exponent))
        .min(policy.max_delay);
    let nanos = u64::try_from(ceiling.as_nanos()).unwrap_or(u64::MAX);
    Duration::from_nanos(rand::random_range(0..=nanos))
}

/// What a server's `Retry-After` asks of the next attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryAfter {
    /// Wait exactly this long, which fits within the policy's `max_delay`.
    Wait(Duration),
    /// The server asked for longer than `max_delay`: stop retrying and return its answer, since
    /// retrying early would most likely be refused again.
    TooLong,
}

/// A `Retry-After` header given as a plain number of seconds. Anything else, such as an HTTP
/// date, gives `None`, and the usual backoff applies.
pub(super) fn retry_after_seconds(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// What waiting `wanted` means for the next attempt under `policy`.
pub(super) fn retry_after(wanted: Duration, policy: &RetryPolicy) -> RetryAfter {
    if wanted <= policy.max_delay {
        RetryAfter::Wait(wanted)
    } else {
        RetryAfter::TooLong
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(value: &str, policy: &RetryPolicy) -> Option<RetryAfter> {
        retry_after_seconds(value).map(|wanted| retry_after(wanted, policy))
    }

    fn retries(idempotent: bool, keyed: bool, failure: Failure) -> bool {
        should_retry(idempotent, keyed, &failure)
    }

    #[test]
    fn idempotent_methods_retry_connection_timeout_and_5xx_but_not_409_or_404() {
        for failure in [
            Failure::Connection,
            Failure::Timeout,
            Failure::Status(429),
            Failure::Status(500),
            Failure::Status(502),
            Failure::Status(503),
            Failure::Status(504),
        ] {
            assert!(retries(true, false, failure), "{failure:?}");
        }
        for status in [409, 404, 422] {
            assert!(!retries(true, false, Failure::Status(status)), "{status}");
        }
    }

    #[test]
    fn non_idempotent_without_a_key_retries_only_when_the_request_was_not_processed() {
        for failure in [Failure::Connection, Failure::Status(429)] {
            assert!(retries(false, false, failure), "{failure:?}");
        }
        for failure in [
            Failure::Timeout,
            Failure::Status(500),
            Failure::Status(502),
            // A proxy can answer 503 after the upstream received the request.
            Failure::Status(503),
            Failure::Status(504),
            Failure::Status(409),
            Failure::Status(404),
        ] {
            assert!(!retries(false, false, failure), "{failure:?}");
        }
    }

    #[test]
    fn non_idempotent_with_a_key_also_retries_timeout_and_5xx_but_not_409() {
        for failure in [
            Failure::Connection,
            Failure::Timeout,
            Failure::Status(429),
            Failure::Status(500),
            Failure::Status(502),
            Failure::Status(503),
            Failure::Status(504),
        ] {
            assert!(retries(false, true, failure), "{failure:?}");
        }
        for status in [409, 404] {
            assert!(!retries(false, true, Failure::Status(status)), "{status}");
        }
    }

    #[test]
    fn errors_no_retry_can_fix_have_no_failure_kind() {
        for error in [
            HttpError::Decode,
            HttpError::ResponseTooLarge,
            HttpError::CircuitOpen,
            HttpError::InvalidRequest {
                reason: "bad".into(),
            },
        ] {
            assert_eq!(Failure::of(&error), None, "{error:?}");
        }
    }

    #[test]
    fn backoff_never_exceeds_the_cap() {
        let policy = RetryPolicy::default();
        for attempt in [1, 2, 5, 30] {
            for _ in 0..50 {
                assert!(backoff(&policy, attempt) <= policy.max_delay);
            }
        }
    }

    #[test]
    fn retry_after_waits_up_to_the_max_delay_and_is_too_long_beyond_it() {
        let policy = RetryPolicy {
            max_delay: Duration::from_secs(2),
            ..RetryPolicy::default()
        };
        let wait = |seconds| Some(RetryAfter::Wait(Duration::from_secs(seconds)));
        assert_eq!(parsed("1", &policy), wait(1));
        assert_eq!(parsed("2", &policy), wait(2));
        assert_eq!(parsed("0", &policy), wait(0));
        assert_eq!(parsed("3", &policy), Some(RetryAfter::TooLong));
        assert_eq!(parsed("3600", &policy), Some(RetryAfter::TooLong));
    }

    #[test]
    fn retry_after_ignores_non_numeric_values() {
        let policy = RetryPolicy::default();
        for value in ["Wed, 21 Oct 2026 07:28:00 GMT", "", "-5"] {
            assert_eq!(parsed(value, &policy), None, "{value:?}");
        }
    }
}
