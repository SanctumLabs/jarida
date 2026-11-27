use crate::domain::access::values::{Reason, ReasonError};
use serde::Deserialize;

/// The body of a rejection: why, as the Publisher is told, and the Viewed Version, the Profile
/// version the Admin was shown by `GET /admin/publishers/{id}`. Both required.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct RejectRequestDto {
    reason: String,
    pub expected_version: u64,
}

// Not derived, so that no log line made from this request can carry the reason.
impl std::fmt::Debug for RejectRequestDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RejectRequestDto")
            .field("expected_version", &self.expected_version)
            .finish_non_exhaustive()
    }
}

impl RejectRequestDto {
    pub fn try_into_domain(&self) -> Result<Reason, ReasonError> {
        Reason::new(&self.reason)
    }
}
