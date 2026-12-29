use super::validation::validate_secret;
use secrecy::SecretString;
use serde::Deserialize;

/// What the monitoring routes expose.
#[derive(Debug, Deserialize, Clone, Default)]
pub struct MonitoringSettings {
    /// The bearer token a scraper sends to `/metrics`, at least 32 bytes. Without one, `/metrics`
    /// answers `404`: it is served on the public port, so it is never open.
    #[serde(default)]
    pub metrics_token: Option<SecretString>,
}

impl MonitoringSettings {
    /// The metrics token, if one is set.
    ///
    /// # Errors
    /// Returns an error naming `monitoring.metrics_token` when it is shorter than 32 bytes.
    pub fn validated_metrics_token(&self) -> anyhow::Result<Option<SecretString>> {
        self.metrics_token
            .as_ref()
            .map(|token| validate_secret("monitoring.metrics_token", token))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_token_is_allowed_and_a_short_one_refused() {
        let with = |token: Option<String>| MonitoringSettings {
            metrics_token: token.map(SecretString::from),
        };
        assert!(with(None).validated_metrics_token().unwrap().is_none());
        assert!(
            with(Some("t".repeat(32)))
                .validated_metrics_token()
                .unwrap()
                .is_some()
        );
        // An empty variable is a mistake, not a way to say "none".
        for short in [String::new(), "t".repeat(31)] {
            assert_eq!(
                with(Some(short))
                    .validated_metrics_token()
                    .unwrap_err()
                    .to_string(),
                "monitoring.metrics_token must be at least 32 bytes"
            );
        }
    }
}
