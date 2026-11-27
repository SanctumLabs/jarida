use crate::domain::access::values::{Reason, ReasonError};
use serde::Deserialize;

/// The body of a rejection or suspension: why, as the Publisher is told. Required.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct ReasonRequestDto {
    reason: String,
}

// Not derived, so that no log line made from this request can carry the reason.
impl std::fmt::Debug for ReasonRequestDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReasonRequestDto").finish_non_exhaustive()
    }
}

impl ReasonRequestDto {
    pub fn try_into_domain(&self) -> Result<Reason, ReasonError> {
        Reason::new(&self.reason)
    }
}
