use crate::domain::newsletter::values::object_key::{ObjectKey, ObjectKeyError};
use serde::Deserialize;

/// The body of an image confirmation: the key of the object the client uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConfirmImageRequestDto {
    object_key: String,
}

impl ConfirmImageRequestDto {
    /// Only parses the key. Whether it is one this Newsletter's image may have is for the domain.
    pub fn try_into_domain(&self) -> Result<ObjectKey, ObjectKeyError> {
        ObjectKey::new(self.object_key.clone())
    }
}
