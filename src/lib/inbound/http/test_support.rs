//! Stand-ins for the services a handler test does not exercise.

use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::SessionId;
use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::accept_invite_request::{
    AcceptInviteError, AcceptInviteRequest,
};
use crate::domain::access::ports::dto::admin::{
    CreateOwnerError, CreateOwnerRequest, InviteAdminError, ListAccountsError, RemoveAccountError,
    ResetPasswordError, ResetPasswordRequest, RevokeInviteError,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::login_request::{
    AuthenticateError, IssuedTokens, LoginError, LoginRequest, LogoutError, RefreshError,
};
use crate::domain::access::values::RefreshToken;
use crate::domain::access::values::{AccountStatus, Role};
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::newsletter::{
    ConfirmImageError, CreateNewsletter, CreateNewsletterError, DeleteNewsletterError,
    GetNewsletterError, ImageUploadError, ListNewslettersError, Page, PublishNewsletterError,
    RemoveImageError, RestoreNewsletterError, UpdateNewsletter, UpdateNewsletterError,
};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::newsletter_images::ImageUpload;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;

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

/// The admin operations of [`NewsletterServicePort`], each `unimplemented!()`, for the services
/// of tests that only read Newsletters publicly.
macro_rules! unimplemented_newsletter_admin_operations {
    () => {
        async fn create(
            &self,
            _: &AuthenticatedAccount,
            _: CreateNewsletter,
        ) -> Result<Newsletter, CreateNewsletterError> {
            unimplemented!("this test never creates a newsletter")
        }

        async fn update(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
            _: UpdateNewsletter,
        ) -> Result<Newsletter, UpdateNewsletterError> {
            unimplemented!("this test never updates a newsletter")
        }

        async fn publish(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
        ) -> Result<Newsletter, PublishNewsletterError> {
            unimplemented!("this test never publishes a newsletter")
        }

        async fn delete(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
        ) -> Result<Newsletter, DeleteNewsletterError> {
            unimplemented!("this test never deletes a newsletter")
        }

        async fn restore(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
        ) -> Result<Newsletter, RestoreNewsletterError> {
            unimplemented!("this test never restores a newsletter")
        }

        async fn start_image_upload(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
            _: ImageKind,
            _: ImageContentType,
            _: u64,
        ) -> Result<ImageUpload, ImageUploadError> {
            unimplemented!("this test never starts an image upload")
        }

        async fn confirm_image(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
            _: ImageKind,
            _: ObjectKey,
        ) -> Result<Newsletter, ConfirmImageError> {
            unimplemented!("this test never confirms an image")
        }

        async fn remove_image(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
            _: ImageKind,
        ) -> Result<Newsletter, RemoveImageError> {
            unimplemented!("this test never removes an image")
        }

        async fn list_for_admins(
            &self,
            _: &AuthenticatedAccount,
        ) -> Result<Vec<Newsletter>, ListNewslettersError> {
            unimplemented!("this test never lists newsletters for admins")
        }

        async fn get_for_admins(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
        ) -> Result<Newsletter, GetNewsletterError> {
            unimplemented!("this test never gets a newsletter for admins")
        }
    };
}

/// A [`NewsletterServicePort`] for tests of other resources: every method is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct UnusedNewsletterService;

impl NewsletterServicePort for UnusedNewsletterService {
    unimplemented_newsletter_admin_operations!();

    fn image_url(&self, _: &ObjectKey) -> String {
        unimplemented!("this test never builds an image URL")
    }

    async fn list_published(&self, _: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
        unimplemented!("this test never lists newsletters")
    }

    async fn get_published(&self, _: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
        unimplemented!("this test never gets a newsletter")
    }

    fn restore_window(&self) -> &RestoreWindow {
        unimplemented!("this test never reads the restore window")
    }
}

/// The public reads of Newsletters for the handler tests.
///
/// It holds `newsletters` in any status: `list_published` and `get_published` answer only the
/// Published ones, as the real service does, and record the [`Page`] asked for in `pages`. With
/// `fails` set, both fail. Images are served from [`StubNewsletterService::CDN`].
#[derive(Debug, Clone)]
pub(crate) struct StubNewsletterService {
    pub newsletters: Vec<Newsletter>,
    pub fails: bool,
    pub pages: std::sync::Arc<std::sync::Mutex<Vec<Page>>>,
    restore_window: RestoreWindow,
}

impl StubNewsletterService {
    pub const CDN: &'static str = "https://cdn.test/media";

    pub fn new(newsletters: Vec<Newsletter>) -> Self {
        Self {
            newsletters,
            fails: false,
            pages: Default::default(),
            restore_window: RestoreWindow::from_days(30).unwrap(),
        }
    }

    pub fn failing() -> Self {
        Self {
            fails: true,
            ..Self::new(Vec::new())
        }
    }

    pub fn pages(&self) -> Vec<Page> {
        self.pages.lock().unwrap().clone()
    }
}

impl NewsletterServicePort for StubNewsletterService {
    unimplemented_newsletter_admin_operations!();

    fn image_url(&self, key: &ObjectKey) -> String {
        format!("{}/{}", Self::CDN, key.as_ref())
    }

    async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
        self.pages.lock().unwrap().push(page);
        if self.fails {
            return Err(anyhow::anyhow!("connection refused"));
        }
        Ok(self
            .newsletters
            .iter()
            .filter(|n| n.status() == NewsletterStatus::Published)
            .cloned()
            .collect())
    }

    async fn get_published(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
        if self.fails {
            return Err(anyhow::anyhow!("connection refused"));
        }
        Ok(self
            .newsletters
            .iter()
            .find(|n| n.id() == id && n.status() == NewsletterStatus::Published)
            .cloned())
    }

    fn restore_window(&self) -> &RestoreWindow {
        &self.restore_window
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

/// How a [`StubAccessService`] answers every admin operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Succeeds,
    Forbidden,
    NotFound,
    AlreadyActive,
    LastOwner,
}

/// Both access ports for the admin handler tests.
///
/// `authenticate` accepts the token `"valid"` as `caller` and refuses any other. Every admin
/// operation answers with `outcome` (or `Unknown` when the outcome does not apply to it) and
/// records its name and arguments in `calls`, so a test can see what the handler asked for.
#[derive(Debug, Clone)]
pub(crate) struct StubAccessService {
    pub caller: AuthenticatedAccount,
    pub outcome: Outcome,
    pub listed: Vec<Account>,
    pub calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl StubAccessService {
    pub const TOKEN: &'static str = "Bearer valid";

    pub fn new(role: Role, outcome: Outcome) -> Self {
        let email = EmailAddress::new("caller@example.com").unwrap();
        let account = Account::restore(AccountId::new(), email, role, AccountStatus::Active);
        Self {
            caller: AuthenticatedAccount {
                account,
                session_id: SessionId::new(),
            },
            outcome,
            listed: Vec::new(),
            calls: Default::default(),
        }
    }

    pub fn owner(outcome: Outcome) -> Self {
        Self::new(Role::Owner, outcome)
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl AuthenticationServicePort for StubAccessService {
    async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
        unimplemented!("the admin handlers never log in")
    }

    async fn refresh(&self, _: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
        unimplemented!("the admin handlers never refresh")
    }

    async fn logout(&self, _: &RefreshToken) -> Result<(), LogoutError> {
        unimplemented!("the admin handlers never log out")
    }

    async fn authenticate(&self, bearer: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
        if bearer == "valid" {
            Ok(self.caller.clone())
        } else {
            Err(AuthenticateError::Unauthenticated)
        }
    }

    async fn accept_invite(&self, _: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
        unimplemented!("the admin handlers never accept an invite")
    }
}

impl AdminServicePort for StubAccessService {
    async fn create_owner(&self, _: &CreateOwnerRequest) -> Result<Account, CreateOwnerError> {
        unimplemented!("the admin handlers never create an owner")
    }

    async fn reset_password(&self, _: &ResetPasswordRequest) -> Result<(), ResetPasswordError> {
        unimplemented!("the admin handlers never reset a password")
    }

    async fn invite_admin(
        &self,
        caller: &AuthenticatedAccount,
        email: &EmailAddress,
    ) -> Result<Account, InviteAdminError> {
        self.record(format!(
            "invite_admin {email} as {}",
            caller.account.id().as_uuid()
        ));
        match self.outcome {
            Outcome::Succeeds => Ok(Account::invited_admin(email.clone())),
            Outcome::Forbidden => Err(InviteAdminError::Forbidden),
            Outcome::NotFound => Err(InviteAdminError::NotFound),
            Outcome::AlreadyActive => Err(InviteAdminError::AlreadyActive),
            Outcome::LastOwner => {
                Err(anyhow::anyhow!("unexpected outcome for invite_admin").into())
            }
        }
    }

    async fn resend_invite(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), InviteAdminError> {
        self.record(format!("resend_invite {}", id.as_uuid()));
        match self.outcome {
            Outcome::Succeeds => Ok(()),
            Outcome::Forbidden => Err(InviteAdminError::Forbidden),
            Outcome::NotFound => Err(InviteAdminError::NotFound),
            Outcome::AlreadyActive => Err(InviteAdminError::AlreadyActive),
            Outcome::LastOwner => {
                Err(anyhow::anyhow!("unexpected outcome for resend_invite").into())
            }
        }
    }

    async fn revoke_invite(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), RevokeInviteError> {
        self.record(format!("revoke_invite {}", id.as_uuid()));
        match self.outcome {
            Outcome::Succeeds => Ok(()),
            Outcome::Forbidden => Err(RevokeInviteError::Forbidden),
            Outcome::NotFound => Err(RevokeInviteError::NotFound),
            Outcome::AlreadyActive | Outcome::LastOwner => {
                Err(anyhow::anyhow!("unexpected outcome for revoke_invite").into())
            }
        }
    }

    async fn remove_account(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), RemoveAccountError> {
        self.record(format!("remove_account {}", id.as_uuid()));
        match self.outcome {
            Outcome::Succeeds => Ok(()),
            Outcome::Forbidden => Err(RemoveAccountError::Forbidden),
            Outcome::NotFound => Err(RemoveAccountError::NotFound),
            Outcome::LastOwner => Err(RemoveAccountError::LastOwner),
            Outcome::AlreadyActive => {
                Err(anyhow::anyhow!("unexpected outcome for remove_account").into())
            }
        }
    }

    async fn list_accounts(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<Vec<Account>, ListAccountsError> {
        self.record("list_accounts".to_string());
        match self.outcome {
            Outcome::Succeeds => Ok(self.listed.clone()),
            Outcome::Forbidden => Err(ListAccountsError::Forbidden),
            _ => Err(anyhow::anyhow!("unexpected outcome for list_accounts").into()),
        }
    }
}

/// Sends `request` to `/api/v1` backed by `service`; returns the status and the body as JSON
/// (`Null` when the body is empty).
pub(crate) async fn send(
    service: &StubAccessService,
    request: actix_web::test::TestRequest,
) -> (u16, serde_json::Value) {
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(UnusedSubscriptionService),
        web::Data::new(service.clone()),
        web::Data::new(UnusedNewsletterService),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    let json = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// GETs `uri` from `/api/v1` backed by `service`; returns the status and the body as JSON (`Null`
/// when the body is not JSON).
pub(crate) async fn get_public(
    service: &StubNewsletterService,
    uri: &str,
) -> (u16, serde_json::Value) {
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(UnusedSubscriptionService),
        web::Data::new(UnusedAccessService),
        web::Data::new(service.clone()),
    )))
    .await;
    let response = test::call_service(&app, test::TestRequest::get().uri(uri).to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

/// A Newsletter in `status`, with the Icon and Banner keys given, for the handler tests.
pub(crate) fn newsletter_fixture(
    name: &str,
    status: NewsletterStatus,
    icon: Option<&str>,
    banner: Option<&str>,
) -> Newsletter {
    use crate::domain::newsletter::entities::newsletter::Stamp;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::slug::Slug;
    use chrono::Utc;

    let name = NewsletterName::new(name).unwrap();
    let stamp = || Stamp {
        at: Utc::now(),
        by: AccountId::new(),
    };
    Newsletter::restore_from_storage(
        NewsletterId::new(),
        name.clone(),
        Slug::from_name(&name),
        Description::new("Notes on writing").unwrap(),
        AccountId::new(),
        status,
        (status != NewsletterStatus::Draft).then(stamp),
        (status == NewsletterStatus::Deleted).then(stamp),
        icon.map(|k| ObjectKey::new(k.to_string()).unwrap()),
        banner.map(|k| ObjectKey::new(k.to_string()).unwrap()),
    )
}
