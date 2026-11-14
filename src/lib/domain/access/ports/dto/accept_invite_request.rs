use crate::domain::access::values::{InviteToken, Password};
use thiserror::Error;

/// A request to accept an Invite: its token and the Password the new Account will have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptInviteRequest {
    token: InviteToken,
    password: Password,
}

impl AcceptInviteRequest {
    pub fn new(token: InviteToken, password: Password) -> Self {
        Self { token, password }
    }

    pub fn token(&self) -> &InviteToken {
        &self.token
    }

    pub fn password(&self) -> &Password {
        &self.password
    }
}

#[derive(Debug, Error)]
pub enum AcceptInviteError {
    /// The token is unknown, used, revoked or expired. These are deliberately not told apart.
    #[error("invalid invite")]
    InvalidInvite,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}
