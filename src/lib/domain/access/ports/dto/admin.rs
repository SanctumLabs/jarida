use crate::domain::access::entities::account::Account;
use crate::domain::access::values::Password;
use crate::domain::outbox::values::enums::MessageStatus;
use crate::domain::shared::values::email::EmailAddress;
use thiserror::Error;

/// An Account as an Owner's list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedAccount {
    pub account: Account,
    /// Where the email of an Invited Account's current Invite stands, expired or not: one
    /// that expired while its email was failing is what the Owner needs to see. `None` for any other
    /// Account, when the Invite was revoked, and once the email's record is deleted.
    pub invite_email: Option<MessageStatus>,
}

/// A request, from the command line, to create the first (or another) Active Owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateOwnerRequest {
    email: EmailAddress,
    password: Password,
    os_user: String,
}

impl CreateOwnerRequest {
    pub fn new(email: EmailAddress, password: Password, os_user: String) -> Self {
        Self {
            email,
            password,
            os_user,
        }
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn password(&self) -> &Password {
        &self.password
    }

    pub fn os_user(&self) -> &str {
        &self.os_user
    }
}

/// A request, from the command line, to give an Active Account a new Password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetPasswordRequest {
    email: EmailAddress,
    password: Password,
    os_user: String,
}

impl ResetPasswordRequest {
    pub fn new(email: EmailAddress, password: Password, os_user: String) -> Self {
        Self {
            email,
            password,
            os_user,
        }
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn password(&self) -> &Password {
        &self.password
    }

    pub fn os_user(&self) -> &str {
        &self.os_user
    }
}

#[derive(Debug, Error)]
pub enum CreateOwnerError {
    #[error("an account with this email address already exists")]
    AccountExists,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ResetPasswordError {
    /// There is no Account with the Email Address, or it is not Active.
    #[error("no active account has this email address")]
    NoActiveAccount,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum InviteAdminError {
    #[error("only an owner can manage admins")]
    Forbidden,

    #[error("the account is already active")]
    AlreadyActive,

    /// The address belongs to a Publisher Account, in any Account Status. An Invite never turns
    /// a Publisher into an Admin.
    #[error("this address belongs to a publisher account and cannot be invited as an admin")]
    IsPublisher,

    /// The address belongs to an Unverified Publisher Account whose verification link is still
    /// live. Once no link is live, the sign-up is abandoned and an Invite takes the Account over.
    #[error("this address has a pending publisher sign-up; try again after its link expires")]
    SignUpPending,

    /// No such Account, or (when resending) one that was removed.
    #[error("account not found")]
    NotFound,

    /// Includes a failure to send the Invite email; the Invite is kept and can be resent.
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RevokeInviteError {
    #[error("only an owner can manage admins")]
    Forbidden,

    /// No such Account, or one that is not Invited.
    #[error("account not found")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RemoveAccountError {
    #[error("only an owner can manage admins")]
    Forbidden,

    #[error("account not found")]
    NotFound,

    #[error("the last active owner cannot be removed")]
    LastOwner,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ListAccountsError {
    #[error("only an owner can manage admins")]
    Forbidden,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}
