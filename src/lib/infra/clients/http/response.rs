use super::error::HttpError;
use serde::de::DeserializeOwned;
use std::fmt;

/// A completed HTTP response with its body already read.
pub struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl HttpResponse {
    pub(super) fn new(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, HttpError> {
        serde_json::from_slice(&self.body).map_err(|_| HttpError::Decode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::clients::http::error::HttpError;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Created {
        id: String,
    }

    #[test]
    fn json_decodes_the_body() {
        let response = HttpResponse::new(200, br#"{"id":"1"}"#.to_vec());
        let created: Created = response.json().unwrap();
        assert_eq!(created.id, "1");
        assert_eq!(response.status(), 200);
    }

    #[test]
    fn debug_does_not_show_the_body() {
        let response = HttpResponse::new(200, b"ursula@example.com".to_vec());
        let debug = format!("{response:?}");
        assert!(!debug.contains("ursula"));
        // The derived impl would print the raw bytes as numbers, so pin the exact output.
        assert_eq!(debug, "HttpResponse { status: 200, body_len: 18, .. }");
    }

    #[test]
    fn empty_body_is_a_decode_error_not_a_panic() {
        let response = HttpResponse::new(200, Vec::new());
        assert!(matches!(
            response.json::<serde_json::Value>(),
            Err(HttpError::Decode)
        ));
    }
}
