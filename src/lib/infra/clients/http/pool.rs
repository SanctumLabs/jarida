use std::time::Duration;

/// Connection pool settings applied to the underlying `reqwest::Client`.
#[derive(Debug, Clone)]
pub struct PoolPolicy {
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_idle_per_host: usize,
    pub tcp_keepalive: Duration,
}

impl Default for PoolPolicy {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(90),
            max_idle_per_host: 8,
            tcp_keepalive: Duration::from_secs(60),
        }
    }
}

impl PoolPolicy {
    pub(super) fn apply(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        builder
            .connect_timeout(self.connect_timeout)
            .pool_idle_timeout(self.idle_timeout)
            .pool_max_idle_per_host(self.max_idle_per_host)
            .tcp_keepalive(self.tcp_keepalive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_values() {
        let policy = PoolPolicy::default();
        assert_eq!(policy.connect_timeout, Duration::from_secs(5));
        assert_eq!(policy.idle_timeout, Duration::from_secs(90));
        assert_eq!(policy.max_idle_per_host, 8);
        assert_eq!(policy.tcp_keepalive, Duration::from_secs(60));
    }

    #[test]
    fn apply_produces_a_buildable_client() {
        assert!(
            PoolPolicy::default()
                .apply(reqwest::Client::builder())
                .build()
                .is_ok()
        );
    }
}
