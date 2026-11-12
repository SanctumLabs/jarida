use crate::domain::shared::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;

/// The body of an invitation: the Email Address to invite.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InviteAdminRequestDto {
    email: String,
}

impl InviteAdminRequestDto {
    pub fn try_into_domain(&self) -> Result<EmailAddress, EmailAddressError> {
        EmailAddress::new(&self.email)
    }
}
