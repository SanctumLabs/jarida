//! Retry budget: caps how many retries a client makes relative to its calls.
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// A token bucket shared by all requests of one client.
///
/// Every call deposits `ratio` of a retry, up to `capacity` retries, and every retry withdraws
/// one. Under a sustained outage the client therefore settles at `ratio` retries per call on
/// average, instead of multiplying its load on a server that is already failing.
///
/// The bucket also refills with time, at `min_retries_per_second`, so a client that makes few
/// calls can still retry after its budget was spent.
pub(super) struct RetryBudget {
    ratio: f64,
    capacity: f64,
    min_retries_per_second: f64,
    state: Mutex<State>,
}

struct State {
    balance: f64,
    last_refill: Instant,
}

impl RetryBudget {
    /// A budget that starts full.
    pub(super) fn new(ratio: f64, capacity: u32, min_retries_per_second: f64) -> Self {
        let capacity = f64::from(capacity);
        Self {
            // `max` also turns a NaN rate into zero.
            ratio: ratio.max(0.0),
            capacity,
            min_retries_per_second: min_retries_per_second.max(0.0),
            state: Mutex::new(State {
                balance: capacity,
                last_refill: Instant::now(),
            }),
        }
    }

    /// Credits one call, up to the capacity.
    pub(super) fn deposit(&self) {
        let mut state = self.lock();
        self.refill(&mut state);
        state.balance = (state.balance + self.ratio).min(self.capacity);
    }

    /// Takes one retry from the budget. Returns `false`, taking nothing, when less than one is left.
    pub(super) fn try_withdraw(&self) -> bool {
        let mut state = self.lock();
        self.refill(&mut state);
        if state.balance >= 1.0 {
            state.balance -= 1.0;
            true
        } else {
            false
        }
    }

    /// Adds the retries earned by the time since the last refill, up to the capacity.
    fn refill(&self, state: &mut State) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(state.last_refill);
        state.last_refill = now;
        state.balance = (state.balance + elapsed.as_secs_f64() * self.min_retries_per_second)
            .min(self.capacity);
    }

    /// The state is plain numbers, so it is valid even if another thread panicked while holding the lock.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn starts_full_and_runs_out() {
        let budget = RetryBudget::new(0.0, 3, 0.0);

        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(!budget.try_withdraw());
    }

    #[test]
    fn deposits_refill_at_the_ratio_and_cap_at_capacity() {
        let budget = RetryBudget::new(0.5, 2, 0.0);
        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(!budget.try_withdraw());

        budget.deposit();
        assert!(!budget.try_withdraw(), "half a retry is not enough");
        budget.deposit();
        assert!(budget.try_withdraw());
        assert!(!budget.try_withdraw());

        for _ in 0..100 {
            budget.deposit();
        }
        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(!budget.try_withdraw(), "the balance never exceeds capacity");
    }

    #[test]
    fn is_safe_to_use_from_many_threads() {
        let budget = Arc::new(RetryBudget::new(0.0, 20, 0.0));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let budget = Arc::clone(&budget);
                std::thread::spawn(move || (0..10).filter(|_| budget.try_withdraw()).count())
            })
            .collect();
        let successes: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();

        assert_eq!(successes, 20);
    }

    fn empty(budget: &RetryBudget) {
        while budget.try_withdraw() {}
    }

    #[test]
    fn an_emptied_budget_refills_over_time_without_deposits() {
        let budget = RetryBudget::new(0.0, 2, 1000.0);
        empty(&budget);

        std::thread::sleep(std::time::Duration::from_millis(20));

        assert!(budget.try_withdraw(), "time alone makes a retry available");
    }

    #[test]
    fn the_time_based_refill_never_exceeds_capacity() {
        let budget = RetryBudget::new(0.0, 2, 1000.0);
        empty(&budget);

        // 50 ms at 1000 per second would bank 50 retries if nothing capped it.
        std::thread::sleep(std::time::Duration::from_millis(50));
        budget.deposit();

        assert_eq!(budget.lock().balance, 2.0);
    }

    #[test]
    fn a_zero_refill_rate_leaves_an_empty_budget_empty() {
        let budget = RetryBudget::new(0.0, 1, 0.0);
        assert!(budget.try_withdraw());

        std::thread::sleep(std::time::Duration::from_millis(20));

        assert!(!budget.try_withdraw());
    }

    #[test]
    fn a_nan_or_negative_refill_rate_is_treated_as_zero() {
        for rate in [f64::NAN, -1000.0] {
            let budget = RetryBudget::new(0.0, 1, rate);
            assert!(budget.try_withdraw());

            std::thread::sleep(std::time::Duration::from_millis(20));

            assert!(!budget.try_withdraw(), "rate {rate}");
        }
    }
}
