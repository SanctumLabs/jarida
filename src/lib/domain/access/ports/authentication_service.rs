use crate::domain::access::ports::dto::accept_invite_request::{
    AcceptInviteError, AcceptInviteRequest,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::login_request::IssuedTokens;
use crate::domain::access::ports::dto::login_request::{
    AuthenticateError, LoginError, LoginRequest, LogoutError, RefreshError,
};
use crate::domain::access::values::RefreshToken;

/// How a client proves who it is, as consumed by inbound adapters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait AuthenticationServicePort: Send + Sync + Clone + 'static {
    /// Log in, starting a Session and returning its first tokens.
    ///
    /// # Errors
    ///
    /// - [LoginError::TooManyAttempts] if the Email Address has failed as often as the login rate
    ///   limit allows within its period; the password is not checked.
    /// - [LoginError::InvalidCredentials] if there is no such Account, the password is wrong or
    ///   the Account is not Active.
    fn login(
        &self,
        req: &LoginRequest,
    ) -> impl Future<Output = Result<IssuedTokens, LoginError>> + Send;

    /// Replace a Refresh Token with a new one in the same Session, with a new Access Token.
    /// Presenting a Refresh Token that was already replaced revokes the whole Session.
    ///
    /// # Errors
    ///
    /// - [RefreshError::InvalidRefreshToken] if the token is unknown, expired, replaced, revoked
    ///   or its Account is not Active.
    fn refresh(
        &self,
        token: &RefreshToken,
    ) -> impl Future<Output = Result<IssuedTokens, RefreshError>> + Send;

    /// End the Session the Refresh Token belongs to. An unknown token changes nothing.
    fn logout(&self, token: &RefreshToken) -> impl Future<Output = Result<(), LogoutError>> + Send;

    /// Find the Active Account an Access Token was issued to, in a Session that is still live.
    ///
    /// # Errors
    ///
    /// - [AuthenticateError::Unauthenticated] if the token is invalid or expired, the Session is
    ///   revoked or the Account is not Active.
    fn authenticate(
        &self,
        bearer: &str,
    ) -> impl Future<Output = Result<AuthenticatedAccount, AuthenticateError>> + Send;

    /// Accept an Invite, giving its Account a Password and making it Active.
    ///
    /// # Errors
    ///
    /// - [AcceptInviteError::InvalidInvite] if the token is unknown, used, revoked or expired.
    fn accept_invite(
        &self,
        req: &AcceptInviteRequest,
    ) -> impl Future<Output = Result<(), AcceptInviteError>> + Send;
}
