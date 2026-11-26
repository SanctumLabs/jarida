use super::environment::Environment;
use super::validation::validate_token_url;
use crate::domain::access::values::{VerificationExpiry, VerificationRequestLimit};
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use std::num::{NonZeroU32, NonZeroUsize};
use std::time::Duration;

/// Rules for Publisher sign-up and email verification.
#[derive(Debug, Deserialize, Clone)]
pub struct PublisherSettings {
    /// The page where a Publisher verifies their Email Address and chooses a password; the
    /// Verification Token is appended to it as a query parameter. An absolute `http` or `https`
    /// URL with no fragment, `https` in production. Has no default: local.yaml and docker.yaml
    /// carry the development address, and production sets it with
    /// `APP_PUBLISHERS__VERIFICATION_URL`.
    pub verification_url: String,
    /// How long a Verification Token can wait to be used.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub verification_expiry_hours: u32,
    /// How many verification requests (sign-ups and resends) an address can make per period.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub verification_requests_per_period: u32,
    /// The rolling period of the verification request limit.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub verification_request_period_minutes: u32,
    /// How many sign-ups and resends may run at once. Both answer `202` before their work is
    /// done; one that arrives while this many are still running does no work and answers the
    /// same `202`. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub max_pending_sign_ups: u32,
    /// How many Newsletters that are not Permanently Deleted an unreviewed Publisher may own.
    /// Names are unique across the service, so this bounds how many one can reserve before an
    /// Admin has reviewed them. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub max_unreviewed_newsletters: u32,
    /// How many sign-ups and resends one client IP may make per `sign_up_ip_period_minutes`,
    /// across all addresses. Counted in memory, so per server instance. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub sign_up_requests_per_ip: u32,
    /// The window of the per-IP limit, from 1 to 1440 minutes.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub sign_up_ip_period_minutes: u32,
    /// Whether the client IP is read from the `Forwarded` or `X-Forwarded-For` header (its
    /// right-most hop) instead of the TCP peer. Set it only behind a reverse proxy that sets that
    /// header; otherwise any client could pick its own IP.
    pub trust_forwarded_for: bool,
}

impl PublisherSettings {
    /// Returns `verification_url`, or an error when it is not an absolute `http` or `https` URL,
    /// or has a fragment, which would swallow the token appended after it. In production it must
    /// be `https`.
    pub fn validated_verification_url(&self, environment: Environment) -> anyhow::Result<String> {
        validate_token_url(
            environment,
            "publishers.verification_url",
            &self.verification_url,
            "https://example.com/verify-email",
        )
    }

    /// How long a Verification Token lasts.
    ///
    /// # Errors
    /// Returns an error if `verification_expiry_hours` is 0 or more than 720.
    pub fn verification_expiry(&self) -> anyhow::Result<VerificationExpiry> {
        VerificationExpiry::from_hours(self.verification_expiry_hours)
            .map_err(|e| anyhow::anyhow!("publishers.verification_expiry_hours: {e}"))
    }

    /// How many verification requests an address can make, and over what period.
    ///
    /// # Errors
    /// Returns an error if `verification_requests_per_period` is 0, or
    /// `verification_request_period_minutes` is 0 or more than 1440.
    pub fn verification_request_limit(&self) -> anyhow::Result<VerificationRequestLimit> {
        VerificationRequestLimit::new(
            self.verification_requests_per_period,
            self.verification_request_period_minutes,
        )
        .map_err(|e| {
            anyhow::anyhow!(
                "publishers.verification_requests_per_period and \
                 publishers.verification_request_period_minutes: {e}"
            )
        })
    }

    /// How many Newsletters an unreviewed Publisher may own.
    ///
    /// # Errors
    /// Returns an error if `max_unreviewed_newsletters` is 0.
    pub fn max_unreviewed_newsletters(&self) -> anyhow::Result<NonZeroUsize> {
        usize::try_from(self.max_unreviewed_newsletters)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| {
                anyhow::anyhow!("publishers.max_unreviewed_newsletters must be at least 1")
            })
    }

    /// How many sign-ups and resends one client IP may make, and over what window.
    ///
    /// # Errors
    /// Returns an error if `sign_up_requests_per_ip` is 0, or `sign_up_ip_period_minutes` is 0
    /// or more than 1440.
    pub fn sign_up_ip_limit(&self) -> anyhow::Result<(NonZeroU32, Duration)> {
        let requests = NonZeroU32::new(self.sign_up_requests_per_ip).ok_or_else(|| {
            anyhow::anyhow!("publishers.sign_up_requests_per_ip must be at least 1")
        })?;
        if !(1..=1440).contains(&self.sign_up_ip_period_minutes) {
            anyhow::bail!("publishers.sign_up_ip_period_minutes must be from 1 to 1440");
        }
        let period = Duration::from_secs(u64::from(self.sign_up_ip_period_minutes) * 60);
        Ok((requests, period))
    }

    /// How many sign-ups and resends may run at once.
    ///
    /// # Errors
    /// Returns an error if `max_pending_sign_ups` is 0.
    pub fn max_pending_sign_ups(&self) -> anyhow::Result<NonZeroUsize> {
        usize::try_from(self.max_pending_sign_ups)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| anyhow::anyhow!("publishers.max_pending_sign_ups must be at least 1"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_with_verification_url(url: &str) -> PublisherSettings {
        PublisherSettings {
            verification_url: url.to_string(),
            verification_expiry_hours: 24,
            verification_requests_per_period: 3,
            verification_request_period_minutes: 60,
            max_pending_sign_ups: 32,
            max_unreviewed_newsletters: 3,
            sign_up_requests_per_ip: 10,
            sign_up_ip_period_minutes: 60,
            trust_forwarded_for: false,
        }
    }

    #[test]
    fn the_per_ip_limit_allows_a_request_over_at_most_a_day() {
        let mut settings = settings_with_verification_url("https://example.com/verify-email");
        let (requests, period) = settings.sign_up_ip_limit().unwrap();
        assert_eq!(requests.get(), 10);
        assert_eq!(period, Duration::from_secs(3600));
        settings.sign_up_ip_period_minutes = 1440;
        assert!(settings.sign_up_ip_limit().is_ok());
        for (requests, minutes, message) in [
            (
                0,
                60,
                "publishers.sign_up_requests_per_ip must be at least 1",
            ),
            (
                10,
                0,
                "publishers.sign_up_ip_period_minutes must be from 1 to 1440",
            ),
            (
                10,
                1441,
                "publishers.sign_up_ip_period_minutes must be from 1 to 1440",
            ),
        ] {
            settings.sign_up_requests_per_ip = requests;
            settings.sign_up_ip_period_minutes = minutes;
            assert_eq!(
                settings.sign_up_ip_limit().unwrap_err().to_string(),
                message,
                "{requests}/{minutes}"
            );
        }
    }

    #[test]
    fn an_unreviewed_publisher_may_own_at_least_one_newsletter() {
        let mut settings = settings_with_verification_url("https://example.com/verify-email");
        for cap in [1, 3] {
            settings.max_unreviewed_newsletters = cap;
            assert_eq!(
                settings.max_unreviewed_newsletters().unwrap().get(),
                cap as usize
            );
        }
        settings.max_unreviewed_newsletters = 0;
        assert_eq!(
            settings
                .max_unreviewed_newsletters()
                .unwrap_err()
                .to_string(),
            "publishers.max_unreviewed_newsletters must be at least 1"
        );
    }

    #[test]
    fn at_least_one_sign_up_or_resend_may_be_pending() {
        let mut settings = settings_with_verification_url("https://example.com/verify-email");
        for capacity in [1, 32] {
            settings.max_pending_sign_ups = capacity;
            assert_eq!(
                settings.max_pending_sign_ups().unwrap().get(),
                capacity as usize
            );
        }
        settings.max_pending_sign_ups = 0;
        let err = settings.max_pending_sign_ups().unwrap_err();
        assert_eq!(
            err.to_string(),
            "publishers.max_pending_sign_ups must be at least 1"
        );
    }

    #[test]
    fn an_absolute_http_or_https_verification_url_is_accepted() {
        for url in [
            "https://example.com/verify-email",
            "http://127.0.0.1:8900/docs/verify-email",
            "https://example.com/verify-email?lang=en",
        ] {
            assert_eq!(
                settings_with_verification_url(url)
                    .validated_verification_url(Environment::Local)
                    .unwrap(),
                url
            );
        }
    }

    #[test]
    fn production_refuses_an_http_verification_url() {
        let err = settings_with_verification_url("http://example.com/verify-email")
            .validated_verification_url(Environment::Production)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "publishers.verification_url must use https in production"
        );
    }

    #[test]
    fn production_accepts_an_https_verification_url() {
        let url = "https://example.com/verify-email";
        assert_eq!(
            settings_with_verification_url(url)
                .validated_verification_url(Environment::Production)
                .unwrap(),
            url
        );
    }

    #[test]
    fn local_and_docker_accept_an_http_verification_url() {
        let url = "http://127.0.0.1:8900/docs/verify-email";
        for environment in [Environment::Local, Environment::Docker] {
            assert_eq!(
                settings_with_verification_url(url)
                    .validated_verification_url(environment)
                    .unwrap(),
                url
            );
        }
    }

    #[test]
    fn a_verification_url_that_is_not_an_absolute_http_url_is_refused() {
        for url in [
            "",
            "/docs/verify-email",
            "example.com/verify-email",
            "ftp://example.com/verify-email",
        ] {
            let err = settings_with_verification_url(url)
                .validated_verification_url(Environment::Local)
                .unwrap_err();
            assert!(
                err.to_string().starts_with(
                    "publishers.verification_url must be an absolute http or https URL"
                ),
                "{url}: {err}"
            );
        }
    }

    #[test]
    fn a_verification_url_with_a_fragment_is_refused() {
        let err = settings_with_verification_url("https://example.com/verify-email#now")
            .validated_verification_url(Environment::Local)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "publishers.verification_url must not have a fragment: the token is appended as a \
             query parameter"
        );
    }

    #[test]
    fn the_verification_expiry_is_between_an_hour_and_720_hours() {
        let mut settings = settings_with_verification_url("https://example.com/verify-email");
        for hours in [1, 24, 720] {
            settings.verification_expiry_hours = hours;
            assert!(settings.verification_expiry().is_ok(), "{hours}");
        }
        for hours in [0, 721] {
            settings.verification_expiry_hours = hours;
            let err = settings.verification_expiry().unwrap_err();
            assert!(
                err.to_string()
                    .starts_with("publishers.verification_expiry_hours"),
                "{hours}: {err}"
            );
        }
    }

    #[test]
    fn the_verification_request_limit_allows_a_request_over_at_most_a_day() {
        let mut settings = settings_with_verification_url("https://example.com/verify-email");
        assert_eq!(settings.verification_request_limit().unwrap().requests(), 3);
        for (requests, minutes) in [(0, 60), (3, 0), (3, 1441)] {
            settings.verification_requests_per_period = requests;
            settings.verification_request_period_minutes = minutes;
            let err = settings.verification_request_limit().unwrap_err();
            assert!(
                err.to_string()
                    .starts_with("publishers.verification_requests_per_period"),
                "{requests}/{minutes}: {err}"
            );
        }
    }
}
