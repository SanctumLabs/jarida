use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::values::image_kind::ImageKind;
use thiserror::Error;
use uuid::Uuid;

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

impl ObjectKey {
    /// The key of one upload: `newsletters/<newsletter id>/<icon|banner>/<id>`, `id` in its
    /// canonical hyphenated form. The one place that knows this layout.
    pub fn upload(newsletter: &NewsletterId, kind: ImageKind, id: Uuid) -> Self {
        Self(format!(
            "newsletters/{}/{}/{}",
            newsletter.as_uuid().hyphenated(),
            kind.as_str(),
            id.hyphenated()
        ))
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
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::values::image_kind::ImageKind;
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

    #[test]
    fn an_upload_key_has_the_documented_layout() {
        let newsletter = NewsletterId::new();
        let id = uuid::Uuid::new_v4();

        let key = ObjectKey::upload(&newsletter, ImageKind::Banner, id);

        assert_eq!(
            key.as_ref(),
            format!("newsletters/{}/banner/{}", newsletter.as_uuid(), id)
        );
    }
}
