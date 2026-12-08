//! Circuit breaker: stops calling a server that keeps failing, and probes it after a pause.
use super::error::HttpError;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// When the breaker opens and how long it stays open.
#[derive(Debug, Clone, Copy)]
pub struct CircuitBreakerPolicy {
    /// Consecutive failed calls that open the breaker. A call counts once, after its retries,
    /// however many attempts it made, so this does not depend on `RetryPolicy::max_attempts`.
    /// Zero is treated as one.
    pub failure_threshold: u32,
    /// How long the breaker stays open before it lets one probe request through.
    pub open_duration: Duration,
}

impl Default for CircuitBreakerPolicy {
    fn default() -> Self {
        Self {
            failure_threshold: 5,
            open_duration: Duration::from_secs(30),
        }
    }
}

/// Whether an attempt's error says the server is down or unreachable.
///
/// Any other outcome, such as a 429 or another 4xx, means the server answered.
pub(super) fn counts_as_failure(error: &HttpError) -> bool {
    matches!(
        error,
        HttpError::Connection
            | HttpError::Timeout
            | HttpError::Status {
                status: 500 | 502 | 503 | 504,
                ..
            }
    )
}

#[derive(Debug, Clone, Copy)]
enum State {
    Closed {
        failures: u32,
    },
    Open {
        until: Instant,
    },
    /// The single probe permit is out.
    HalfOpen,
}

/// A breaker shared by every request of one client. Cloning is cheap and clones share state.
#[derive(Clone)]
pub(super) struct CircuitBreaker {
    policy: CircuitBreakerPolicy,
    state: Arc<Mutex<State>>,
}

impl CircuitBreaker {
    pub(super) fn new(policy: CircuitBreakerPolicy) -> Self {
        Self {
            policy,
            state: Arc::new(Mutex::new(State::Closed { failures: 0 })),
        }
    }

    /// Permission to make one call (all its attempts), or `None` while the circuit is open.
    pub(super) fn try_acquire(&self) -> Option<Permit> {
        let mut state = self.lock();
        let probe = match *state {
            State::Closed { .. } => false,
            State::Open { until } if Instant::now() >= until => {
                *state = State::HalfOpen;
                true
            }
            State::Open { .. } | State::HalfOpen => return None,
        };
        Some(Permit {
            breaker: Some(self.clone()),
            probe,
        })
    }

    /// A probe's success closes the breaker; any success while closed resets the count.
    ///
    /// A normal permit resolved after the breaker opened is stale and changes nothing, so only
    /// the probe moves the breaker out of half-open.
    fn record_success(&self, probe: bool) {
        let closed = {
            let mut state = self.lock();
            match *state {
                State::HalfOpen if probe => {
                    *state = State::Closed { failures: 0 };
                    true
                }
                State::Closed { .. } => {
                    *state = State::Closed { failures: 0 };
                    false
                }
                State::Open { .. } | State::HalfOpen => false,
            }
        };
        if closed {
            tracing::info!("circuit breaker closed");
        }
    }

    /// A failed probe reopens the breaker; while closed, the threshold of consecutive failures opens it.
    fn record_failure(&self, probe: bool) {
        let opened = {
            let mut state = self.lock();
            let open = match *state {
                State::HalfOpen => probe,
                State::Closed { failures } => {
                    let failures = failures.saturating_add(1);
                    *state = State::Closed { failures };
                    failures >= self.policy.failure_threshold.max(1)
                }
                State::Open { .. } => false,
            };
            if open {
                *state = State::Open {
                    until: Instant::now() + self.policy.open_duration,
                };
            }
            open
        };
        if opened {
            tracing::warn!(
                open_ms = self.policy.open_duration.as_millis() as u64,
                "circuit breaker opened"
            );
        }
    }

    /// The state is plain data, so it is valid even if another thread panicked while holding the lock.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a call holding a permit may keep sending attempts. A normal permit is admitted
    /// while the breaker is closed; the probe while the breaker is half-open, which only the
    /// probe itself can end. Changes nothing.
    fn admits(&self, probe: bool) -> bool {
        match *self.lock() {
            State::Closed { .. } => !probe,
            State::HalfOpen => probe,
            State::Open { .. } => false,
        }
    }

    /// The probe ended without a verdict: let the next request probe immediately.
    fn release_probe(&self) {
        let mut state = self.lock();
        if matches!(*state, State::HalfOpen) {
            *state = State::Open {
                until: Instant::now(),
            };
        }
    }
}

/// Permission for one call. Resolve it once, from the call's final outcome, with
/// [`Permit::success`], [`Permit::failure`] or [`Permit::resolve_error`].
///
/// Dropping an unresolved permit does nothing, unless it is the half-open probe: then the probe
/// slot is handed back, so the breaker never stays half-open with no probe out, and the next
/// request probes immediately. An unresolved probe is neither a success nor a failure.
pub(super) struct Permit {
    /// `None` once the permit is resolved, so `Drop` acts only on unresolved permits.
    breaker: Option<CircuitBreaker>,
    probe: bool,
}

impl Permit {
    /// Whether this permit is the half-open probe, whose call makes a single attempt.
    pub(super) fn is_probe(&self) -> bool {
        self.probe
    }

    /// Whether the call holding this permit may send another attempt: false once another call
    /// opened the breaker. The probe stays admitted until it is resolved. Consumes nothing.
    pub(super) fn still_admitted(&self) -> bool {
        self.breaker
            .as_ref()
            .is_some_and(|breaker| breaker.admits(self.probe))
    }

    /// The server answered.
    pub(super) fn success(mut self) {
        if let Some(breaker) = self.breaker.take() {
            breaker.record_success(self.probe);
        }
    }

    /// The server is down or unreachable.
    pub(super) fn failure(mut self) {
        if let Some(breaker) = self.breaker.take() {
            breaker.record_failure(self.probe);
        }
    }

    /// Resolves the permit from a failed call's final error.
    ///
    /// An invalid request never reached the server, so it says nothing about its health: the
    /// permit is left unresolved and dropped, which hands the probe slot back if it was the probe.
    pub(super) fn resolve_error(self, error: &HttpError) {
        if matches!(error, HttpError::InvalidRequest { .. }) {
            drop(self);
        } else if counts_as_failure(error) {
            self.failure();
        } else {
            self.success();
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(breaker) = self.breaker.take()
            && self.probe
        {
            breaker.release_probe();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;

    const OPEN: Duration = Duration::from_millis(30);

    fn breaker(failure_threshold: u32) -> CircuitBreaker {
        CircuitBreaker::new(CircuitBreakerPolicy {
            failure_threshold,
            open_duration: OPEN,
        })
    }

    fn fail(breaker: &CircuitBreaker, times: u32) {
        for _ in 0..times {
            breaker.try_acquire().expect("closed").failure();
        }
    }

    /// Opens a threshold-2 breaker and waits until the probe is due.
    fn half_open_due() -> CircuitBreaker {
        let breaker = breaker(2);
        fail(&breaker, 2);
        assert!(breaker.try_acquire().is_none());
        sleep(OPEN + Duration::from_millis(5));
        breaker
    }

    #[test]
    fn opens_after_the_threshold_of_consecutive_failures() {
        let breaker = breaker(3);

        fail(&breaker, 2);
        assert!(
            breaker.try_acquire().is_some(),
            "still closed below the threshold"
        );
        fail(&breaker, 1);

        assert!(breaker.try_acquire().is_none());
    }

    #[test]
    fn a_success_resets_the_failure_count() {
        let breaker = breaker(3);

        fail(&breaker, 2);
        breaker.try_acquire().unwrap().success();
        fail(&breaker, 2);

        assert!(
            breaker.try_acquire().is_some(),
            "only 2 consecutive failures"
        );
        fail(&breaker, 1);
        assert!(breaker.try_acquire().is_none());
    }

    #[test]
    fn dropping_a_normal_permit_does_nothing() {
        let breaker = breaker(2);

        fail(&breaker, 1);
        drop(breaker.try_acquire().unwrap());
        assert!(
            breaker.try_acquire().is_some(),
            "a dropped permit is not a failure"
        );
        fail(&breaker, 1);

        assert!(
            breaker.try_acquire().is_none(),
            "nor a success that resets the count"
        );
    }

    #[test]
    fn half_open_lets_exactly_one_probe_through() {
        let breaker = half_open_due();

        let probe = breaker.try_acquire();

        assert!(probe.is_some());
        assert!(breaker.try_acquire().is_none());
        assert!(breaker.clone().try_acquire().is_none());
    }

    #[test]
    fn a_successful_probe_closes_the_breaker() {
        let breaker = half_open_due();

        breaker.try_acquire().unwrap().success();

        assert!(breaker.try_acquire().is_some());
        assert!(breaker.try_acquire().is_some(), "closed, not another probe");
        // Closing resets the count: one failure is below the threshold.
        fail(&breaker, 1);
        assert!(breaker.try_acquire().is_some());
    }

    #[test]
    fn a_failed_probe_reopens_it_for_a_full_open_duration() {
        let breaker = half_open_due();

        breaker.try_acquire().unwrap().failure();

        assert!(breaker.try_acquire().is_none());
        sleep(OPEN / 2);
        assert!(
            breaker.try_acquire().is_none(),
            "open for the full duration"
        );
        sleep(OPEN / 2 + Duration::from_millis(5));
        assert!(breaker.try_acquire().is_some(), "a new probe after it");
    }

    #[test]
    fn a_dropped_probe_permit_lets_the_next_request_probe_immediately() {
        let breaker = half_open_due();

        drop(breaker.try_acquire().unwrap());

        let next = breaker.try_acquire();
        assert!(next.is_some(), "the probe slot is back, with no new wait");
        assert!(breaker.try_acquire().is_none(), "a probe, not closed");
    }

    #[test]
    fn a_permit_from_before_it_opened_does_not_close_or_reopen_it() {
        let breaker = breaker(2);
        let stale_success = breaker.try_acquire().unwrap();
        let stale_failure = breaker.try_acquire().unwrap();
        fail(&breaker, 2);

        stale_success.success();
        assert!(breaker.try_acquire().is_none(), "still open");

        sleep(OPEN + Duration::from_millis(5));
        let probe = breaker.try_acquire().unwrap();
        stale_failure.failure();
        assert!(breaker.try_acquire().is_none(), "still half-open");

        probe.success();
        assert!(breaker.try_acquire().is_some(), "the probe alone decides");
    }

    #[test]
    fn a_normal_permit_stays_admitted_until_another_call_opens_the_breaker() {
        let breaker = breaker(1);
        let retrying = breaker.try_acquire().unwrap();
        assert!(retrying.still_admitted());

        fail(&breaker, 1);

        assert!(!retrying.still_admitted(), "the breaker opened under it");
        // Checking consumes nothing: the permit can still be resolved, and it is stale.
        retrying.failure();
        sleep(OPEN + Duration::from_millis(5));
        assert!(breaker.try_acquire().is_some(), "a probe is due as usual");
    }

    #[test]
    fn the_probe_stays_admitted_while_it_is_out() {
        let breaker = half_open_due();
        let probe = breaker.try_acquire().unwrap();

        assert!(probe.still_admitted());
        assert!(probe.still_admitted(), "asking twice changes nothing");
        assert!(breaker.try_acquire().is_none(), "still the only probe");
    }

    #[test]
    fn a_normal_permit_is_not_admitted_while_another_call_probes() {
        let breaker = breaker(2);
        let stale = breaker.try_acquire().unwrap();
        fail(&breaker, 2);
        sleep(OPEN + Duration::from_millis(5));
        let _probe = breaker.try_acquire().unwrap();

        assert!(!stale.still_admitted());
    }

    fn invalid_request() -> HttpError {
        HttpError::InvalidRequest {
            reason: "request could not be built".into(),
        }
    }

    #[test]
    fn an_invalid_request_neither_counts_nor_resets_the_failures() {
        let breaker = breaker(2);

        fail(&breaker, 1);
        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&invalid_request());
        assert!(breaker.try_acquire().is_some(), "not counted as a failure");
        fail(&breaker, 1);

        assert!(breaker.try_acquire().is_none(), "nor as a success");
    }

    #[test]
    fn a_probe_that_never_reaches_the_server_hands_the_slot_back_without_closing() {
        let breaker = half_open_due();

        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&invalid_request());

        let next = breaker.try_acquire();
        assert!(next.is_some(), "the probe slot is back, with no new wait");
        assert!(breaker.try_acquire().is_none(), "a probe, not closed");
    }

    #[test]
    fn resolve_error_counts_server_failures_and_treats_answers_as_success() {
        let breaker = breaker(2);

        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&HttpError::Timeout);
        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&HttpError::Status {
                status: 429,
                body: String::new(),
                retry_after: None,
            });
        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&HttpError::Connection);
        assert!(breaker.try_acquire().is_some(), "the 429 reset the count");
        breaker
            .try_acquire()
            .unwrap()
            .resolve_error(&HttpError::Timeout);

        assert!(breaker.try_acquire().is_none());
    }

    #[test]
    fn clones_share_state() {
        let breaker = breaker(2);
        let clone = breaker.clone();

        fail(&breaker, 1);
        fail(&clone, 1);

        assert!(breaker.try_acquire().is_none());
        assert!(clone.try_acquire().is_none());
    }

    #[test]
    fn a_zero_threshold_opens_on_the_first_failure() {
        let breaker = breaker(0);

        assert!(breaker.try_acquire().is_some());
        fail(&breaker, 1);

        assert!(breaker.try_acquire().is_none());
    }

    #[test]
    fn only_down_or_unreachable_outcomes_count_as_failures() {
        let status = |status| HttpError::Status {
            status,
            body: String::new(),
            retry_after: None,
        };
        for error in [
            HttpError::Connection,
            HttpError::Timeout,
            status(500),
            status(502),
            status(503),
            status(504),
        ] {
            assert!(counts_as_failure(&error), "{error:?}");
        }
        for error in [
            status(400),
            status(404),
            status(409),
            status(429),
            status(501),
            HttpError::Decode,
            HttpError::ResponseTooLarge,
        ] {
            assert!(!counts_as_failure(&error), "{error:?}");
        }
    }
}
