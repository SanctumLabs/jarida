use crate::domain::access::values::{IssuedAccessToken, Password, RefreshToken};
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A request to log in: the Email Address of an Account and the Password it is claimed to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRequest {
    email: EmailAddress,
    password: Password,
}

impl LoginRequest {
    pub fn new(email: EmailAddress, password: Password) -> Self {
        Self { email, password }
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn password(&self) -> &Password {
        &self.password
    }
}

/// What a client gets for starting or continuing a Session: a short-lived Access Token and the
/// Refresh Token that replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedTokens {
    pub access: IssuedAccessToken,
    pub refresh: RefreshToken,
}

#[derive(Debug, Error)]
pub enum LoginError {
    /// The email address is unknown, the password is wrong or the Account is not Active. These
    /// are deliberately not told apart.
    #[error("invalid email or password")]
    InvalidCredentials,

    /// Too many recent failures for the Email Address; no password was checked.
    #[error("too many login attempts")]
    TooManyAttempts { retry_at: DateTime<Utc> },

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RefreshError {
    /// The Refresh Token is unknown, expired, replaced, revoked or its Account is not Active.
    #[error("invalid refresh token")]
    InvalidRefreshToken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum LogoutError {
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum AuthenticateError {
    /// The Access Token is invalid or expired, its Session is revoked or its Account is not Active.
    #[error("unauthenticated")]
    Unauthenticated,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}
