//! Retry budget: caps how many retries a client makes relative to its calls.
use std::sync::{Mutex, MutexGuard};

/// A token bucket shared by all requests of one client.
///
/// Every call deposits `ratio` of a retry, up to `capacity` retries, and every retry withdraws
/// one. Under a sustained outage the client therefore settles at `ratio` retries per call on
/// average, instead of multiplying its load on a server that is already failing.
pub(super) struct RetryBudget {
    ratio: f64,
    capacity: f64,
    balance: Mutex<f64>,
}

impl RetryBudget {
    /// A budget that starts full.
    pub(super) fn new(ratio: f64, capacity: u32) -> Self {
        let capacity = f64::from(capacity);
        Self {
            // `max` also turns a NaN ratio into zero.
            ratio: ratio.max(0.0),
            capacity,
            balance: Mutex::new(capacity),
        }
    }

    /// Credits one call, up to the capacity.
    pub(super) fn deposit(&self) {
        let mut balance = self.lock();
        *balance = (*balance + self.ratio).min(self.capacity);
    }

    /// Takes one retry from the budget. Returns `false`, taking nothing, when less than one is left.
    pub(super) fn try_withdraw(&self) -> bool {
        let mut balance = self.lock();
        if *balance >= 1.0 {
            *balance -= 1.0;
            true
        } else {
            false
        }
    }

    /// The balance is a plain number, so it is valid even if another thread panicked while holding the lock.
    fn lock(&self) -> MutexGuard<'_, f64> {
        self.balance.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn starts_full_and_runs_out() {
        let budget = RetryBudget::new(0.0, 3);

        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(budget.try_withdraw());
        assert!(!budget.try_withdraw());
    }

    #[test]
    fn deposits_refill_at_the_ratio_and_cap_at_capacity() {
        let budget = RetryBudget::new(0.5, 2);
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
        let budget = Arc::new(RetryBudget::new(0.0, 20));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let budget = Arc::clone(&budget);
                std::thread::spawn(move || (0..10).filter(|_| budget.try_withdraw()).count())
            })
            .collect();
        let successes: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();

        assert_eq!(successes, 20);
    }
}
