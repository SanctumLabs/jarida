use crate::domain::newsletter::values::removal_reason::{RemovalReason, RemovalReasonError};
use serde::Deserialize;
use thiserror::Error;

/// The body of a Removal: `{ "reason": "..." }`, where the reason is optional and a blank one counts as none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct RemoveSubscriptionRequestDto {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseRemoveSubscriptionHttpRequestError {
    /// The body is not a JSON object of the expected shape.
    #[error("invalid request body")]
    Body,

    #[error(transparent)]
    Reason(#[from] RemovalReasonError),
}

impl RemoveSubscriptionRequestDto {
    /// Reads the body, which may be empty: a Removal needs no reason.
    pub fn from_body(body: &[u8]) -> Result<Self, ParseRemoveSubscriptionHttpRequestError> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::default());
        }
        serde_json::from_slice(body).map_err(|_| ParseRemoveSubscriptionHttpRequestError::Body)
    }

    pub fn try_into_domain(
        &self,
    ) -> Result<Option<RemovalReason>, ParseRemoveSubscriptionHttpRequestError> {
        // A blank reason, like an empty form field, is no reason.
        Ok(self
            .reason
            .as_deref()
            .filter(|reason| !reason.trim().is_empty())
            .map(RemovalReason::new)
            .transpose()?)
    }
}
