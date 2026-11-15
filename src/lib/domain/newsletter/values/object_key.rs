use thiserror::Error;

/// Where an image is stored in object storage: `newsletters/<newsletter id>/<icon|banner>/<uuid>`.
/// It is never reused.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectKey(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("an object key must not be blank")]
pub struct ObjectKeyError;

impl ObjectKey {
    pub fn new(raw: String) -> Result<Self, ObjectKeyError> {
        if raw.trim().is_empty() {
            return Err(ObjectKeyError);
        }
        Ok(Self(raw))
    }
}

impl AsRef<str> for ObjectKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::ObjectKey;
    use claims::{assert_err, assert_ok};

    #[test]
    fn a_key_keeps_its_text() {
        let key = assert_ok!(ObjectKey::new("newsletters/1/icon/2".to_string()));
        assert_eq!(key.as_ref(), "newsletters/1/icon/2");
    }

    #[test]
    fn a_blank_key_is_refused() {
        assert_err!(ObjectKey::new(String::new()));
        assert_err!(ObjectKey::new("  ".to_string()));
    }
}
