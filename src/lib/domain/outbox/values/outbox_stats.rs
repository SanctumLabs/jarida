use chrono::TimeDelta;

/// The state of one relay lane's messages, at one moment, across every instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneStats {
    /// Messages not finished: waiting, in flight or due a retry.
    pub pending: u64,
    /// Pending messages with at least one failed attempt. It rises when the email service fails.
    pub retrying: u64,
    /// How long the longest-due message no relay holds has been due; zero when none is. It rises
    /// when no relay runs, or the relays are too slow. It does not rise during an outage of the
    /// email service, because a failed message is not due again until its retry.
    pub oldest_due: TimeDelta,
    /// The age of the oldest pending message; zero when there is none. It rises in an outage.
    pub oldest_pending: TimeDelta,
    /// Dead messages still kept.
    pub dead: u64,
    /// Messages that died in the last hour.
    pub dead_last_hour: u64,
}

impl Default for LaneStats {
    fn default() -> Self {
        Self {
            pending: 0,
            retrying: 0,
            oldest_due: TimeDelta::zero(),
            oldest_pending: TimeDelta::zero(),
            dead: 0,
            dead_last_hour: 0,
        }
    }
}

/// The state of the outbox, per relay lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutboxStats {
    /// Every kind but Issue Emails.
    pub transactional: LaneStats,
    /// Issue Emails.
    pub bulk: LaneStats,
}

impl OutboxStats {
    /// Each lane with the name the relay's logs give it.
    pub fn lanes(&self) -> [(&'static str, &LaneStats); 2] {
        [("transactional", &self.transactional), ("bulk", &self.bulk)]
    }
}
