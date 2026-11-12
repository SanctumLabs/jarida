//! Stand-ins for the services a handler test does not exercise.

use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::accept_invite_request::{
    AcceptInviteError, AcceptInviteRequest,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::login_request::{
    AuthenticateError, IssuedTokens, LoginError, LoginRequest, LogoutError, RefreshError,
};
use crate::domain::access::values::RefreshToken;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;

/// Implements [`AdminServicePort`] for `$service`, every method `unimplemented!()`, for tests of
/// handlers that never call it.
macro_rules! unused_admin_service {
    ($service:ty) => {
        impl crate::domain::access::ports::admin_service::AdminServicePort for $service {
            async fn create_owner(
                &self,
                _: &crate::domain::access::ports::dto::admin::CreateOwnerRequest,
            ) -> Result<
                crate::domain::access::entities::account::Account,
                crate::domain::access::ports::dto::admin::CreateOwnerError,
            > {
                unimplemented!("this test never creates an owner")
            }

            async fn reset_password(
                &self,
                _: &crate::domain::access::ports::dto::admin::ResetPasswordRequest,
            ) -> Result<(), crate::domain::access::ports::dto::admin::ResetPasswordError> {
                unimplemented!("this test never resets a password")
            }

            async fn invite_admin(
                &self,
                _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
                _: &crate::domain::shared::values::email::EmailAddress,
            ) -> Result<
                crate::domain::access::entities::account::Account,
                crate::domain::access::ports::dto::admin::InviteAdminError,
            > {
                unimplemented!("this test never invites an admin")
            }

            async fn resend_invite(
                &self,
                _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
                _: &crate::domain::shared::ids::AccountId,
            ) -> Result<(), crate::domain::access::ports::dto::admin::InviteAdminError> {
                unimplemented!("this test never resends an invite")
            }

            async fn revoke_invite(
                &self,
                _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
                _: &crate::domain::shared::ids::AccountId,
            ) -> Result<(), crate::domain::access::ports::dto::admin::RevokeInviteError> {
                unimplemented!("this test never revokes an invite")
            }

            async fn remove_account(
                &self,
                _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
                _: &crate::domain::shared::ids::AccountId,
            ) -> Result<(), crate::domain::access::ports::dto::admin::RemoveAccountError> {
                unimplemented!("this test never removes an account")
            }

            async fn list_accounts(
                &self,
                _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
            ) -> Result<
                Vec<crate::domain::access::entities::account::Account>,
                crate::domain::access::ports::dto::admin::ListAccountsError,
            > {
                unimplemented!("this test never lists accounts")
            }
        }
    };
}
pub(crate) use unused_admin_service;

/// A [`SubscriptionServicePort`] for tests of other resources: every method is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct UnusedSubscriptionService;

impl SubscriptionServicePort for UnusedSubscriptionService {
    async fn subscribe(&self, _: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        unimplemented!("this test never subscribes")
    }

    async fn confirm(&self, _: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
        unimplemented!("this test never confirms")
    }
}

/// The access ports for tests of other resources: every method is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct UnusedAccessService;

impl AuthenticationServicePort for UnusedAccessService {
    async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
        unimplemented!("this test never logs in")
    }

    async fn refresh(&self, _: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
        unimplemented!("this test never refreshes")
    }

    async fn logout(&self, _: &RefreshToken) -> Result<(), LogoutError> {
        unimplemented!("this test never logs out")
    }

    async fn authenticate(&self, _: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
        unimplemented!("this test never authenticates")
    }

    async fn accept_invite(&self, _: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
        unimplemented!("this test never accepts an invite")
    }
}

unused_admin_service!(UnusedAccessService);
