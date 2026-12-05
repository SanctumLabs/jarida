use std::fmt;

/// A payload as the adapter stored it. The domain never reads `json`.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedPayload {
    pub version: i16,
    pub json: String,
}

impl fmt::Debug for EncodedPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedPayload")
            .field("version", &self.version)
            .field("len", &self.json.len())
            .finish()
    }
}

#[cfg(test)]
mod encoded_payload_tests {
    use super::*;

    #[test]
    fn an_encoded_payload_debugs_without_its_json() {
        let p = EncodedPayload {
            version: 1,
            json: r#"{"token":"secret"}"#.into(),
        };
        let shown = format!("{p:?}");
        assert!(!shown.contains("secret"));
        assert!(shown.contains('1'));
        assert!(shown.contains("18"));
    }
}
