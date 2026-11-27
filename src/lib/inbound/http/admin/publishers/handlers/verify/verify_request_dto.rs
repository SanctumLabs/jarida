use serde::Deserialize;

/// The body of a verify: the Viewed Version, the Profile version the Admin was shown by
/// `GET /admin/publishers/{id}`. Required, so an Admin approves only what they saw.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VerifyRequestDto {
    pub expected_version: u64,
}
