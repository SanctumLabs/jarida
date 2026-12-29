use crate::domain::access::values::PostalAddress;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use std::time::Duration;

/// Issues and their fan-out.
#[derive(Debug, Deserialize, Clone)]
pub struct IssueSettings {
    /// Printed in the footer of a staff-owned Newsletter's Issue Emails, which have no Publisher
    /// Profile to take a Postal Address from. Unset, those Sends are refused.
    #[serde(default)]
    pub platform_postal_address: Option<String>,
    /// Whether this instance runs the fan-out worker. If it is off on every instance, Issues stay
    /// Sending and no Issue Email is recorded.
    pub fanout_enabled: bool,
    /// Issue Emails recorded per fan-out transaction.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub fanout_chunk_size: u32,
    /// How long an idle fan-out worker waits before looking for a Sending Issue again.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub fanout_poll_interval_milliseconds: u64,
    /// How long a worker's claim on an Issue lasts without progress before another may take it.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub fanout_lease_seconds: u64,
}

/// More would hold one transaction too long; 1 000 rows take tens of milliseconds.
const MAX_CHUNK_SIZE: u32 = 10_000;

impl IssueSettings {
    /// The platform Postal Address, if set.
    ///
    /// # Errors
    /// Returns an error if it is set but not a valid Postal Address.
    pub fn platform_postal_address(&self) -> anyhow::Result<Option<PostalAddress>> {
        self.platform_postal_address
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())
            .map(PostalAddress::new)
            .transpose()
            .map_err(|e| anyhow::anyhow!("issues.platform_postal_address: {e}"))
    }

    /// The chunk size, poll interval and lease of the fan-out worker.
    ///
    /// # Errors
    /// Returns an error if any is 0, the chunk size is over 10 000, or the lease is under 10
    /// seconds.
    pub fn fanout(&self) -> anyhow::Result<(u32, Duration, Duration)> {
        if self.fanout_chunk_size == 0 || self.fanout_chunk_size > MAX_CHUNK_SIZE {
            anyhow::bail!(
                "issues.fanout_chunk_size must be from 1 to {MAX_CHUNK_SIZE}, got {}",
                self.fanout_chunk_size
            );
        }
        if self.fanout_poll_interval_milliseconds == 0 {
            anyhow::bail!("issues.fanout_poll_interval_milliseconds must be at least 1");
        }
        if self.fanout_lease_seconds < 10 {
            anyhow::bail!(
                "issues.fanout_lease_seconds must be at least 10, got {}",
                self.fanout_lease_seconds
            );
        }
        Ok((
            self.fanout_chunk_size,
            Duration::from_millis(self.fanout_poll_interval_milliseconds),
            Duration::from_secs(self.fanout_lease_seconds),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::IssueSettings;

    fn settings() -> IssueSettings {
        IssueSettings {
            platform_postal_address: None,
            fanout_enabled: true,
            fanout_chunk_size: 1000,
            fanout_poll_interval_milliseconds: 1000,
            fanout_lease_seconds: 60,
        }
    }

    #[test]
    fn the_fanout_settings_are_bounded() {
        assert!(settings().fanout().is_ok());
        for broken in [
            IssueSettings {
                fanout_chunk_size: 0,
                ..settings()
            },
            IssueSettings {
                fanout_chunk_size: 10_001,
                ..settings()
            },
            IssueSettings {
                fanout_poll_interval_milliseconds: 0,
                ..settings()
            },
            IssueSettings {
                fanout_lease_seconds: 9,
                ..settings()
            },
        ] {
            assert!(broken.fanout().is_err());
        }
    }

    #[test]
    fn a_blank_platform_address_is_none_and_a_bad_one_fails() {
        assert!(settings().platform_postal_address().unwrap().is_none());
        let blank = IssueSettings {
            platform_postal_address: Some("  ".to_string()),
            ..settings()
        };
        assert!(blank.platform_postal_address().unwrap().is_none());
        let set = IssueSettings {
            platform_postal_address: Some("1 Main Street\nNairobi".to_string()),
            ..settings()
        };
        assert!(set.platform_postal_address().unwrap().is_some());
        let bad = IssueSettings {
            platform_postal_address: Some("a\u{7}b".to_string()),
            ..settings()
        };
        assert!(bad.platform_postal_address().is_err());
    }
}
