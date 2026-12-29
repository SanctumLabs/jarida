//! When the state of the outbox needs a person: the thresholds, and what crosses them.

use chrono::TimeDelta;

use crate::domain::outbox::values::outbox_stats::OutboxStats;

/// The figures past which someone should look. A figure at its threshold crosses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertThresholds {
    /// For [`oldest_due`](crate::domain::outbox::values::outbox_stats::LaneStats::oldest_due), on
    /// either lane.
    pub oldest_due: TimeDelta,
    /// For the age of the oldest pending transactional message. The bulk lane has no such
    /// threshold: a large Send has old pending messages when all is well.
    pub transactional_oldest_pending: TimeDelta,
    /// For the messages that died in the last hour, on either lane. Not for every Dead message
    /// kept: some address is always being rejected, so that alarm would never clear.
    pub dead_per_hour: u64,
}

/// What a [`Breach`] is about, and so where to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Concern {
    /// Messages are due and no relay takes them.
    RelayBehind,
    /// Messages are attempted and keep failing.
    DeliveryFailing,
    /// Messages were given up on.
    MessagesDying,
}

impl Concern {
    pub fn as_str(&self) -> &'static str {
        match self {
            Concern::RelayBehind => "relay_behind",
            Concern::DeliveryFailing => "delivery_failing",
            Concern::MessagesDying => "messages_dying",
        }
    }
}

/// A figure at or past its threshold: seconds, or a number of messages for
/// [`Concern::MessagesDying`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breach {
    pub lane: &'static str,
    pub concern: Concern,
    pub value: u64,
    pub threshold: u64,
}

impl AlertThresholds {
    /// Every threshold `stats` crosses.
    pub fn breaches(&self, stats: &OutboxStats) -> Vec<Breach> {
        let seconds = |delta: TimeDelta| u64::try_from(delta.num_seconds()).unwrap_or(0);
        let mut breaches = Vec::new();
        let mut check = |lane, concern, value, threshold| {
            if value >= threshold {
                breaches.push(Breach {
                    lane,
                    concern,
                    value,
                    threshold,
                });
            }
        };
        for (lane, figures) in stats.lanes() {
            check(
                lane,
                Concern::RelayBehind,
                seconds(figures.oldest_due),
                seconds(self.oldest_due),
            );
            check(
                lane,
                Concern::MessagesDying,
                figures.dead_last_hour,
                self.dead_per_hour,
            );
        }
        check(
            "transactional",
            Concern::DeliveryFailing,
            seconds(stats.transactional.oldest_pending),
            seconds(self.transactional_oldest_pending),
        );
        breaches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::outbox::values::outbox_stats::LaneStats;

    const THRESHOLDS: AlertThresholds = AlertThresholds {
        oldest_due: TimeDelta::seconds(300),
        transactional_oldest_pending: TimeDelta::seconds(600),
        dead_per_hour: 10,
    };

    fn concerns(stats: OutboxStats) -> Vec<(&'static str, Concern)> {
        THRESHOLDS
            .breaches(&stats)
            .iter()
            .map(|b| (b.lane, b.concern))
            .collect()
    }

    #[test]
    fn an_idle_outbox_crosses_nothing() {
        assert!(concerns(OutboxStats::default()).is_empty());
    }

    #[test]
    fn a_figure_alerts_at_its_threshold_and_not_below() {
        let due = |seconds| OutboxStats {
            bulk: LaneStats {
                oldest_due: TimeDelta::seconds(seconds),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(concerns(due(299)).is_empty());
        assert_eq!(concerns(due(300)), [("bulk", Concern::RelayBehind)]);
        assert_eq!(
            THRESHOLDS.breaches(&due(301)),
            [Breach {
                lane: "bulk",
                concern: Concern::RelayBehind,
                value: 301,
                threshold: 300,
            }]
        );
    }

    #[test]
    fn an_outage_alerts_though_no_message_is_due() {
        let outage = LaneStats {
            pending: 4,
            retrying: 4,
            oldest_pending: TimeDelta::seconds(900),
            ..Default::default()
        };
        assert_eq!(
            concerns(OutboxStats {
                transactional: outage,
                ..Default::default()
            }),
            [("transactional", Concern::DeliveryFailing)]
        );
        // A large Send has old pending messages when all is well.
        assert!(
            concerns(OutboxStats {
                bulk: outage,
                ..Default::default()
            })
            .is_empty()
        );
    }

    #[test]
    fn only_recent_deaths_alert() {
        let dead = |dead, dead_last_hour| OutboxStats {
            transactional: LaneStats {
                dead,
                dead_last_hour,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(concerns(dead(5000, 9)).is_empty());
        assert_eq!(
            concerns(dead(10, 10)),
            [("transactional", Concern::MessagesDying)]
        );
    }
}
