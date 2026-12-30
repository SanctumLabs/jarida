use crate::domain::access::entities::account::Account;
use crate::domain::access::ports::dto::admin::{
    CreateOwnerError, CreateOwnerRequest, InviteAdminError, ListAccountsError, ListedAccount,
    RemoveAccountError, ResetPasswordError, ResetPasswordRequest, RevokeInviteError,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;

/// How Accounts are created and managed, as consumed by inbound adapters (the HTTP admin API
/// and the command line).
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Operations that take an [AuthenticatedAccount] are for Owners only: for any other role they
/// fail with `Forbidden` before anything is read or written.
pub trait AdminServicePort: Send + Sync + Clone + 'static {
    /// Create an Active Owner with a Password. Audited with the command line as Actor.
    ///
    /// # Errors
    ///
    /// - [CreateOwnerError::AccountExists] if an Account has the Email Address.
    fn create_owner(
        &self,
        req: &CreateOwnerRequest,
    ) -> impl Future<Output = Result<Account, CreateOwnerError>> + Send;

    /// Replace the Password of an Active Account and end all its Sessions. Audited with the
    /// command line as Actor.
    ///
    /// # Errors
    ///
    /// - [ResetPasswordError::NoActiveAccount] if there is no such Account or it is not Active.
    fn reset_password(
        &self,
        req: &ResetPasswordRequest,
    ) -> impl Future<Output = Result<(), ResetPasswordError>> + Send;

    /// Invite an Admin by Email Address and send them the Invite. An Invited Account is sent a
    /// fresh Invite (the old one stops working); a Removed Account is invited again under the
    /// same [AccountId], unless it is a Publisher. An abandoned Publisher sign-up (an Unverified
    /// Account with no live Verification Token) is taken over: it becomes an Invited Admin under
    /// the same [AccountId] and loses its Publisher Profile.
    ///
    /// # Errors
    ///
    /// - [InviteAdminError::Forbidden] unless the caller may manage admins.
    /// - [InviteAdminError::AlreadyActive] if the Account is Active.
    /// - [InviteAdminError::IsPublisher] if the Account is an Active or Removed Publisher;
    ///   nothing changes.
    /// - [InviteAdminError::SignUpPending] if the Account is an Unverified Publisher with a live
    ///   Verification Token; nothing changes.
    /// - [InviteAdminError::Unknown] if the email could not be sent; the Invite is kept and
    ///   [Self::resend_invite] can try again.
    fn invite_admin(
        &self,
        caller: &AuthenticatedAccount,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Account, InviteAdminError>> + Send;

    /// Replace the usable Invite of an Invited Account with a new one and send it.
    ///
    /// # Errors
    ///
    /// - [InviteAdminError::Forbidden] unless the caller may manage admins.
    /// - [InviteAdminError::NotFound] if there is no such Account, or it is Removed.
    /// - [InviteAdminError::AlreadyActive] if the Account is Active.
    fn resend_invite(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> impl Future<Output = Result<(), InviteAdminError>> + Send;

    /// Revoke the usable Invite of an Invited Account, which stays Invited.
    ///
    /// # Errors
    ///
    /// - [RevokeInviteError::Forbidden] unless the caller may manage admins.
    /// - [RevokeInviteError::NotFound] if there is no such Invited Account.
    fn revoke_invite(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> impl Future<Output = Result<(), RevokeInviteError>> + Send;

    /// Remove an Account, ending its Sessions and revoking its Invites.
    ///
    /// # Errors
    ///
    /// - [RemoveAccountError::Forbidden] unless the caller may manage admins.
    /// - [RemoveAccountError::NotFound] if there is no such Account.
    /// - [RemoveAccountError::LastOwner] if it is the last Active Owner.
    fn remove_account(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> impl Future<Output = Result<(), RemoveAccountError>> + Send;

    /// Every Account, whatever its status.
    ///
    /// # Errors
    ///
    /// - [ListAccountsError::Forbidden] unless the caller may manage admins.
    fn list_accounts(
        &self,
        caller: &AuthenticatedAccount,
    ) -> impl Future<Output = Result<Vec<ListedAccount>, ListAccountsError>> + Send;
}
