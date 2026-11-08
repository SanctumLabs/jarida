const IDEMPOTENCY_KEY: &str = "Idempotency-Key";

/// Per-request settings: extra headers, including an optional idempotency key.
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    headers: Vec<(String, String)>,
}

impl RequestOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn with_idempotency_key(self, key: impl Into<String>) -> Self {
        self.with_header(IDEMPOTENCY_KEY, key)
    }

    pub(super) fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub(super) fn has_idempotency_key(&self) -> bool {
        self.headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(IDEMPOTENCY_KEY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idempotency_key_is_detected_case_insensitively() {
        let options = RequestOptions::new().with_header("idempotency-key", "k");
        assert!(options.has_idempotency_key());
        assert!(!RequestOptions::new().has_idempotency_key());
    }

    #[test]
    fn with_idempotency_key_sets_the_canonical_header() {
        let options = RequestOptions::new().with_idempotency_key("k");
        assert!(
            options
                .headers()
                .contains(&("Idempotency-Key".to_string(), "k".to_string()))
        );
    }
}
