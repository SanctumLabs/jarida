use super::validation::validate_secret;
use crate::domain::outbox::alerts::AlertThresholds;
use crate::domain::outbox::retry_schedule::RetrySchedule;
use crate::domain::outbox::values::redrive::RedriveWindows;
use chrono::TimeDelta;
use secrecy::SecretString;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use std::time::Duration;

/// How the outbox relay delivers the emails the application owes.
#[derive(Debug, Deserialize, Clone)]
pub struct OutboxSettings {
    /// Whether this instance runs the relay. Turn it off to run the relay on some instances only;
    /// if it is off everywhere, emails queue and none is sent.
    pub relay_enabled: bool,
    /// How long the relay waits after a tick that did not fill a batch. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub poll_interval_milliseconds: u64,
    /// How many messages one tick claims and sends, one at a time. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub batch_size: u32,
    /// How long a claim holds a message before another relay may take it. It must cover the
    /// whole batch: at least twice `batch_size` times the send timeout.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub lease_seconds: u64,
    /// How many times a message is attempted before it ends Dead.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub max_attempts: u32,
    /// The wait after the first failed attempt; it doubles with each further one.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub backoff_base_seconds: u64,
    /// The longest wait between two attempts.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub backoff_max_seconds: u64,
    /// How long the email service remembers an Idempotency-Key. The retry schedule must end
    /// before it.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub provider_key_retention_hours: u64,
    /// How long a Delivered or Discarded message is kept before it is deleted. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub settled_retention_days: u64,
    /// How long a Dead message is kept before it is deleted, so it can be looked into or sent
    /// again. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub dead_retention_days: u64,
    /// How long a Delivered or Discarded Issue Email is kept before it is deleted. Shorter than
    /// `settled_retention_days`, since a blast adds a row per Subscriber. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub bulk_retention_hours: u64,
    /// Derives the invite and verification tokens from outbox message ids, so they are never
    /// stored. Has no default: local.yaml and docker.yaml carry development keys, and every other
    /// environment sets `APP_OUTBOX__TOKEN_KEY`. Rotating it invalidates every invite and
    /// verification link already sent.
    #[serde(default)]
    pub token_key: Option<SecretString>,
    /// The bulk lane, which carries Issue Emails apart from transactional mail.
    pub bulk: BulkSettings,
    /// When the state of the outbox is logged as a warning.
    pub alerts: AlertSettings,
}

/// The check each instance makes of the outbox, warning in the log when a figure is past its
/// threshold.
#[derive(Debug, Deserialize, Clone)]
pub struct AlertSettings {
    /// How often each instance checks. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub check_interval_seconds: u64,
    /// Warn when a message on either lane has been due this long and no relay has taken it.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub oldest_due_seconds: u64,
    /// Warn when a transactional message is this old and still pending.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub transactional_oldest_pending_seconds: u64,
    /// Warn when this many messages died on one lane in the last hour.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub dead_per_hour: u64,
}

impl AlertSettings {
    /// How often to check, and the thresholds.
    ///
    /// # Errors
    /// Returns an error naming the setting if one is 0 (a threshold of 0 would always warn) or
    /// too long to count.
    pub fn validated(&self) -> anyhow::Result<(Duration, AlertThresholds)> {
        for (name, value) in [
            ("check_interval_seconds", self.check_interval_seconds),
            ("oldest_due_seconds", self.oldest_due_seconds),
            (
                "transactional_oldest_pending_seconds",
                self.transactional_oldest_pending_seconds,
            ),
            ("dead_per_hour", self.dead_per_hour),
        ] {
            if value == 0 {
                anyhow::bail!("outbox.alerts.{name} must be at least 1");
            }
        }
        let seconds = |name: &str, value: u64| {
            i64::try_from(value)
                .ok()
                .and_then(TimeDelta::try_seconds)
                .ok_or_else(|| anyhow::anyhow!("outbox.alerts.{name} is too long"))
        };
        Ok((
            Duration::from_secs(self.check_interval_seconds),
            AlertThresholds {
                oldest_due: seconds("oldest_due_seconds", self.oldest_due_seconds)?,
                transactional_oldest_pending: seconds(
                    "transactional_oldest_pending_seconds",
                    self.transactional_oldest_pending_seconds,
                )?,
                dead_per_hour: self.dead_per_hour,
            },
        ))
    }
}

/// The relay's bulk lane: Issue Emails, claimed in large batches and sent concurrently, so a
/// blast never holds up a Confirmation Request and a Confirmation Request never slows a blast.
#[derive(Debug, Deserialize, Clone)]
pub struct BulkSettings {
    /// Whether this instance runs the bulk lane. Off everywhere, Issue Emails queue unsent.
    pub enabled: bool,
    /// How many Issue Emails one tick claims and hands to the email service. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub batch_size: u32,
    /// How many single sends are in flight at once while the email service has no batch
    /// endpoint. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub concurrency: u32,
    /// How long an Issue's and its Newsletter's state is cached: how long a blast runs on after a
    /// Cancel or Unpublish, besides finishing the batch in hand. 0 reads them every batch.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub state_ttl_seconds: u64,
    /// How long a claim holds a bulk message. At least
    /// `2 x ceil(batch_size / concurrency) x the send timeout`.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub lease_seconds: u64,
}

impl BulkSettings {
    /// How many rounds of concurrent sends one batch takes at most.
    fn rounds(&self) -> u32 {
        self.batch_size.div_ceil(self.concurrency.max(1))
    }

    /// How long one bulk batch may run before it is aborted and retried: twice a round of sends
    /// per round. The lease check requires the lease to cover it.
    pub fn deadline(&self, send_timeout: Duration) -> Duration {
        send_timeout.saturating_mul(self.rounds()).saturating_mul(2)
    }

    /// The state cache's TTL.
    pub fn state_ttl(&self) -> Duration {
        Duration::from_secs(self.state_ttl_seconds)
    }

    /// The lease, once the batch size and concurrency are valid and it covers a whole batch cut
    /// off at its deadline.
    ///
    /// # Errors
    /// Returns an error naming the setting if `batch_size` or `concurrency` is 0, or if
    /// `lease_seconds` is shorter than `2 x ceil(batch_size / concurrency) x send_timeout`.
    pub fn validated_lease(&self, send_timeout: Duration) -> anyhow::Result<TimeDelta> {
        if self.batch_size == 0 {
            anyhow::bail!("outbox.bulk.batch_size must be at least 1");
        }
        if self.concurrency == 0 {
            anyhow::bail!("outbox.bulk.concurrency must be at least 1");
        }
        let minimum = self.deadline(send_timeout);
        if Duration::from_secs(self.lease_seconds) < minimum {
            anyhow::bail!(
                "outbox.bulk.lease_seconds is {} but must be at least {} (2 x ceil(outbox.bulk.batch_size {} / outbox.bulk.concurrency {}) x the {} s send timeout)",
                self.lease_seconds,
                minimum.as_secs_f64().ceil(),
                self.batch_size,
                self.concurrency,
                send_timeout.as_secs_f64(),
            );
        }
        i64::try_from(self.lease_seconds)
            .ok()
            .and_then(TimeDelta::try_seconds)
            .ok_or_else(|| anyhow::anyhow!("outbox.bulk.lease_seconds is too long"))
    }
}

impl OutboxSettings {
    /// The retry schedule these settings describe.
    ///
    /// # Errors
    /// Returns an error if a duration is too long to count, or the schedule is invalid or its
    /// worst case reaches `provider_key_retention_hours`.
    pub fn retry_schedule(&self) -> anyhow::Result<RetrySchedule> {
        self.retry_schedule_holding("lease_seconds", self.lease_seconds)
    }

    /// The retry schedule of the bulk lane, whose claims hold for `outbox.bulk.lease_seconds`.
    ///
    /// # Errors
    /// As [`OutboxSettings::retry_schedule`].
    pub fn bulk_retry_schedule(&self) -> anyhow::Result<RetrySchedule> {
        self.retry_schedule_holding("bulk.lease_seconds", self.bulk.lease_seconds)
    }

    fn retry_schedule_holding(
        &self,
        lease_name: &str,
        lease: u64,
    ) -> anyhow::Result<RetrySchedule> {
        let seconds = |name: &str, value: u64| {
            i64::try_from(value)
                .ok()
                .and_then(TimeDelta::try_seconds)
                .ok_or_else(|| anyhow::anyhow!("outbox.{name} is too long"))
        };
        let retention = i64::try_from(self.provider_key_retention_hours)
            .ok()
            .and_then(TimeDelta::try_hours)
            .ok_or_else(|| anyhow::anyhow!("outbox.provider_key_retention_hours is too long"))?;
        RetrySchedule::new(
            seconds("backoff_base_seconds", self.backoff_base_seconds)?,
            seconds("backoff_max_seconds", self.backoff_max_seconds)?,
            self.max_attempts,
            seconds(lease_name, lease)?,
            retention,
        )
        .map_err(|e| anyhow::anyhow!("outbox retry schedule: {e}"))
    }

    /// How old a Dead message may be for its re-drive to be unable to send a second copy: young
    /// enough that a whole new retry schedule ends while the email service remembers its key.
    ///
    /// # Errors
    /// As [`OutboxSettings::retry_schedule`].
    pub fn redrive_windows(&self) -> anyhow::Result<RedriveWindows> {
        let now = TimeDelta::zero();
        Ok(RedriveWindows {
            transactional: self.retry_schedule()?.refund_window(now),
            bulk: self.bulk_retry_schedule()?.refund_window(now),
        })
    }

    /// How long finished messages are kept: Delivered and Discarded ones, the same for Issue
    /// Emails, then Dead ones.
    ///
    /// # Errors
    /// Returns an error if a retention is 0 or too long to count.
    pub fn retention(&self) -> anyhow::Result<(TimeDelta, TimeDelta, TimeDelta)> {
        let days = |name: &str, value: u64| {
            if value == 0 {
                anyhow::bail!("outbox.{name} must be at least 1");
            }
            i64::try_from(value)
                .ok()
                .and_then(TimeDelta::try_days)
                .ok_or_else(|| anyhow::anyhow!("outbox.{name} is too long"))
        };
        if self.bulk_retention_hours == 0 {
            anyhow::bail!("outbox.bulk_retention_hours must be at least 1");
        }
        let bulk = i64::try_from(self.bulk_retention_hours)
            .ok()
            .and_then(TimeDelta::try_hours)
            .ok_or_else(|| anyhow::anyhow!("outbox.bulk_retention_hours is too long"))?;
        Ok((
            days("settled_retention_days", self.settled_retention_days)?,
            bulk,
            days("dead_retention_days", self.dead_retention_days)?,
        ))
    }

    /// How long the relay waits between ticks that did not fill a batch.
    ///
    /// # Errors
    /// Returns an error if `poll_interval_milliseconds` is 0.
    pub fn poll_interval(&self) -> anyhow::Result<Duration> {
        if self.poll_interval_milliseconds == 0 {
            anyhow::bail!("outbox.poll_interval_milliseconds must be at least 1");
        }
        Ok(Duration::from_millis(self.poll_interval_milliseconds))
    }

    /// The token derivation key, or an error when it is not set or is shorter than 32 bytes.
    ///
    /// # Errors
    /// Returns an error naming `outbox.token_key` and `APP_OUTBOX__TOKEN_KEY` when it is missing,
    /// and one naming `outbox.token_key` when it is shorter than 32 bytes.
    pub fn validated_token_key(&self) -> anyhow::Result<SecretString> {
        let key = self.token_key.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "outbox.token_key is not set; set APP_OUTBOX__TOKEN_KEY (at least 32 bytes)"
            )
        })?;
        validate_secret("outbox.token_key", key)
    }

    /// The lease, once it is known to cover a whole batch of sends of at most `send_timeout`
    /// each, twice over.
    ///
    /// # Errors
    /// Returns an error naming `outbox.lease_seconds` and the minimum if the lease is shorter
    /// than `2 × batch_size × send_timeout`, and if `batch_size` is 0.
    pub fn validated_lease(&self, send_timeout: Duration) -> anyhow::Result<TimeDelta> {
        if self.batch_size == 0 {
            anyhow::bail!("outbox.batch_size must be at least 1");
        }
        let minimum = send_timeout
            .checked_mul(self.batch_size)
            .and_then(|batch| batch.checked_mul(2))
            .ok_or_else(|| {
                anyhow::anyhow!("outbox.batch_size times the send timeout is too long")
            })?;
        let lease = Duration::from_secs(self.lease_seconds);
        if lease < minimum {
            anyhow::bail!(
                "outbox.lease_seconds is {} but must be at least {} (2 x outbox.batch_size {} x the {} s send timeout)",
                self.lease_seconds,
                minimum.as_secs_f64().ceil(),
                self.batch_size,
                send_timeout.as_secs_f64(),
            );
        }
        i64::try_from(self.lease_seconds)
            .ok()
            .and_then(TimeDelta::try_seconds)
            .ok_or_else(|| anyhow::anyhow!("outbox.lease_seconds is too long"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> OutboxSettings {
        OutboxSettings {
            relay_enabled: true,
            poll_interval_milliseconds: 1000,
            batch_size: 5,
            lease_seconds: 120,
            max_attempts: 10,
            backoff_base_seconds: 10,
            backoff_max_seconds: 3600,
            provider_key_retention_hours: 24,
            settled_retention_days: 7,
            dead_retention_days: 30,
            bulk_retention_hours: 48,
            token_key: Some(SecretString::from("k".repeat(32))),
            bulk: BulkSettings {
                enabled: true,
                batch_size: 100,
                concurrency: 16,
                state_ttl_seconds: 2,
                lease_seconds: 300,
            },
            alerts: AlertSettings {
                check_interval_seconds: 60,
                oldest_due_seconds: 300,
                transactional_oldest_pending_seconds: 600,
                dead_per_hour: 10,
            },
        }
    }

    #[test]
    fn the_default_bulk_lease_fits_seven_rounds_of_ten_second_sends() {
        // ceil(100 / 16) = 7 rounds; 300 s >= 2 x 7 x 10 s = 140 s
        let bulk = defaults().bulk;
        assert_eq!(
            bulk.deadline(Duration::from_secs(10)),
            Duration::from_secs(140)
        );
        assert_eq!(
            bulk.validated_lease(Duration::from_secs(10)).unwrap(),
            TimeDelta::seconds(300)
        );
        assert!(defaults().bulk_retry_schedule().is_ok());
    }

    #[test]
    fn a_short_bulk_lease_or_zero_concurrency_is_refused_naming_the_setting() {
        let mut bulk = defaults().bulk;
        bulk.lease_seconds = 139;
        let error = bulk
            .validated_lease(Duration::from_secs(10))
            .unwrap_err()
            .to_string();
        assert!(error.contains("outbox.bulk.lease_seconds"), "{error}");
        assert!(error.contains("at least 140"), "{error}");

        bulk.concurrency = 0;
        let error = bulk
            .validated_lease(Duration::from_secs(10))
            .unwrap_err()
            .to_string();
        assert!(error.contains("outbox.bulk.concurrency"), "{error}");
    }

    #[test]
    fn a_re_drive_is_safe_for_about_twenty_hours_with_the_default_schedule() {
        let windows = defaults().redrive_windows().unwrap();
        let hours = TimeDelta::hours(20)..TimeDelta::hours(23);
        assert!(hours.contains(&windows.transactional), "{windows:?}");
        assert!(hours.contains(&windows.bulk), "{windows:?}");
        // A bulk claim holds longer, so its schedule may end later.
        assert!(windows.bulk < windows.transactional);
    }

    #[test]
    fn a_zero_alert_setting_is_refused_naming_it() {
        assert!(defaults().alerts.validated().is_ok());
        let mut alerts = defaults().alerts;
        alerts.dead_per_hour = 0;
        let error = alerts.validated().unwrap_err().to_string();
        assert!(error.contains("outbox.alerts.dead_per_hour"), "{error}");
    }

    #[test]
    fn retention_is_read_in_days() {
        assert_eq!(
            defaults().retention().unwrap(),
            (
                TimeDelta::days(7),
                TimeDelta::hours(48),
                TimeDelta::days(30)
            )
        );
    }

    #[test]
    fn a_zero_retention_is_refused_naming_the_setting() {
        let mut settings = defaults();
        settings.dead_retention_days = 0;
        let error = settings.retention().unwrap_err().to_string();
        assert!(error.contains("outbox.dead_retention_days"), "{error}");
    }

    #[test]
    fn the_default_lease_fits_five_ten_second_sends() {
        // 120 s >= 2 x 5 x 10 s
        let lease = defaults().validated_lease(Duration::from_secs(10)).unwrap();
        assert_eq!(lease, TimeDelta::seconds(120));
    }

    #[test]
    fn a_short_lease_is_refused_naming_the_setting() {
        let mut settings = defaults();
        settings.lease_seconds = 99;
        let error = settings
            .validated_lease(Duration::from_secs(10))
            .unwrap_err()
            .to_string();
        assert!(error.contains("outbox.lease_seconds"), "{error}");
        assert!(error.contains("at least 100"), "{error}");
    }

    #[test]
    fn the_default_schedule_is_valid() {
        let schedule = defaults().retry_schedule().unwrap();
        assert_eq!(schedule.max_attempts(), 10);
    }

    #[test]
    fn production_requires_a_token_key() {
        let mut settings = defaults();
        settings.token_key = None;
        let error = settings.validated_token_key().unwrap_err().to_string();
        assert!(error.contains("outbox.token_key"), "{error}");
        assert!(error.contains("APP_OUTBOX__TOKEN_KEY"), "{error}");
    }

    #[test]
    fn a_short_token_key_is_refused() {
        let mut settings = defaults();
        settings.token_key = Some(SecretString::from("k".repeat(31)));
        assert_eq!(
            settings.validated_token_key().unwrap_err().to_string(),
            "outbox.token_key must be at least 32 bytes"
        );
    }

    #[test]
    fn a_32_byte_token_key_is_accepted() {
        assert!(defaults().validated_token_key().is_ok());
    }
}
