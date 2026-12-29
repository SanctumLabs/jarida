//! Stand-ins for the services a handler test does not exercise.

use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::SessionId;
use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::accept_invite_request::{
    AcceptInviteError, AcceptInviteRequest,
};
use crate::domain::access::ports::dto::admin::{
    CreateOwnerError, CreateOwnerRequest, InviteAdminError, ListAccountsError, ListedAccount,
    RemoveAccountError, ResetPasswordError, ResetPasswordRequest, RevokeInviteError,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::login_request::{
    AuthenticateError, IssuedTokens, LoginError, LoginRequest, LogoutError, RefreshError,
};
use crate::domain::access::values::RefreshToken;
use crate::domain::access::values::{AccountStatus, Role};
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::issue::{
    CreateIssue, CreateIssueError, EditIssueError, GetIssueError,
};
use crate::domain::newsletter::ports::dto::newsletter::{
    ConfirmImageError, CreateNewsletter, CreateNewsletterError, DeleteNewsletterError,
    GetNewsletterError, ImageUploadError, ListNewslettersError, Page, PublishNewsletterError,
    RemoveImageError, RestoreNewsletterError, UnpublishError, UpdateNewsletter,
    UpdateNewsletterError,
};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::ports::newsletter_images::ImageUpload;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use crate::domain::outbox::values::redrive::{DeadFilter, DeadMessage, RedriveTarget, Redriven};
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::publishers::sign_up_ip_limit::SignUpIpLimit;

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
                Vec<crate::domain::access::ports::dto::admin::ListedAccount>,
                crate::domain::access::ports::dto::admin::ListAccountsError,
            > {
                unimplemented!("this test never lists accounts")
            }
        }
    };
}
pub(crate) use unused_admin_service;

/// The Unsubscribe, Admin Lookup and Removal operations of [`SubscriptionServicePort`], each
/// `unimplemented!()`, for the stub services of handlers that never call them.
macro_rules! unimplemented_unsubscribe_and_removal_operations {
    () => {
        async fn unsubscribe(
            &self,
            _: &crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken,
        ) -> Result<
            crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed,
            crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError,
        > {
            unimplemented!("this test never unsubscribes")
        }

        $crate::inbound::http::test_support::unimplemented_lookup_removal_and_link_operations!();
    };
}
pub(crate) use unimplemented_unsubscribe_and_removal_operations;

/// The Admin Lookup, Removal and Unsubscribe Link operations of [`SubscriptionServicePort`], each
/// `unimplemented!()`, for stubs that implement `unsubscribe` themselves.
macro_rules! unimplemented_lookup_removal_and_link_operations {
    () => {
        async fn lookup(
            &self,
            _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
            _: &crate::domain::newsletter::entities::id::NewsletterId,
            _: &crate::domain::newsletter::values::email::EmailAddress,
        ) -> Result<
            crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription,
            crate::domain::newsletter::ports::dto::admin_subscription::LookupError,
        > {
            unimplemented!("this test never looks up a subscription")
        }

        async fn remove(
            &self,
            _: &crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount,
            _: &crate::domain::newsletter::entities::id::NewsletterId,
            _: &crate::domain::newsletter::entities::id::SubscriptionId,
            _: Option<crate::domain::newsletter::values::removal_reason::RemovalReason>,
        ) -> Result<
            crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription,
            crate::domain::newsletter::ports::dto::admin_subscription::RemoveError,
        > {
            unimplemented!("this test never removes a subscription")
        }

        fn unsubscribe_link(
            &self,
            _: &crate::domain::newsletter::entities::subscription::Subscription,
        ) -> String {
            unimplemented!("this test never builds an unsubscribe link")
        }
    };
}
pub(crate) use unimplemented_lookup_removal_and_link_operations;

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

    unimplemented_unsubscribe_and_removal_operations!();
}

/// What [`StubUnsubscribeService`] answers an Unsubscribe with.
#[derive(Debug, Clone)]
pub(crate) enum UnsubscribeOutcome {
    Ends(crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed),
    UnknownToken,
    Fails,
}

/// A [`SubscriptionServicePort`] whose Unsubscribe answers with a fixed outcome and records each
/// call (the token's text), so a test can assert that a request never reached the service. Every
/// other operation is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct StubUnsubscribeService {
    outcome: UnsubscribeOutcome,
    calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl StubUnsubscribeService {
    pub fn new(outcome: UnsubscribeOutcome) -> Self {
        Self {
            outcome,
            calls: Default::default(),
        }
    }

    /// The text of each token the service was asked to Unsubscribe, in order.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl SubscriptionServicePort for StubUnsubscribeService {
    async fn subscribe(&self, _: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        unimplemented!("this test never subscribes")
    }

    async fn confirm(&self, _: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
        unimplemented!("this test never confirms")
    }

    async fn unsubscribe(
        &self,
        token: &crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken,
    ) -> Result<
        crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed,
        crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError,
    > {
        use crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError;
        self.calls.lock().unwrap().push(token.as_str().to_string());
        match &self.outcome {
            UnsubscribeOutcome::Ends(unsubscribed) => Ok(unsubscribed.clone()),
            UnsubscribeOutcome::UnknownToken => Err(UnsubscribeError::UnknownToken),
            UnsubscribeOutcome::Fails => Err(anyhow::anyhow!(STUB_CAUSE).into()),
        }
    }

    unimplemented_lookup_removal_and_link_operations!();
}

/// What [`StubAdminSubscriptionService`] answers an Admin Lookup or Removal with.
#[derive(Debug, Clone)]
pub(crate) enum AdminSubscriptionOutcome {
    Shows(crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription),
    NotFound,
    Forbidden,
    Fails,
}

/// A [`SubscriptionServicePort`] whose Admin Lookup and Removal answer with a fixed outcome and
/// record each call, so a test can assert that a request never reached the service. Every other
/// operation is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct StubAdminSubscriptionService {
    outcome: AdminSubscriptionOutcome,
    calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl StubAdminSubscriptionService {
    pub fn new(outcome: AdminSubscriptionOutcome) -> Self {
        Self {
            outcome,
            calls: Default::default(),
        }
    }

    /// Each call, in order: `lookup <newsletter> <email>` or
    /// `remove <newsletter> <subscription> <reason or ->`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl SubscriptionServicePort for StubAdminSubscriptionService {
    async fn subscribe(&self, _: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        unimplemented!("this test never subscribes")
    }

    async fn confirm(&self, _: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
        unimplemented!("this test never confirms")
    }

    async fn unsubscribe(
        &self,
        _: &crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken,
    ) -> Result<
        crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed,
        crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError,
    > {
        unimplemented!("this test never unsubscribes")
    }

    async fn lookup(
        &self,
        _: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        email: &EmailAddress,
    ) -> Result<
        crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription,
        crate::domain::newsletter::ports::dto::admin_subscription::LookupError,
    > {
        use crate::domain::newsletter::ports::dto::admin_subscription::LookupError;
        self.calls.lock().unwrap().push(format!(
            "lookup {} {}",
            newsletter_id.as_uuid(),
            email.as_ref()
        ));
        match &self.outcome {
            AdminSubscriptionOutcome::Shows(shown) => Ok(shown.clone()),
            AdminSubscriptionOutcome::NotFound => Err(LookupError::NotFound),
            AdminSubscriptionOutcome::Forbidden => Err(LookupError::Forbidden),
            AdminSubscriptionOutcome::Fails => Err(anyhow::anyhow!(STUB_CAUSE).into()),
        }
    }

    async fn remove(
        &self,
        _: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        subscription_id: &crate::domain::newsletter::entities::id::SubscriptionId,
        reason: Option<crate::domain::newsletter::values::removal_reason::RemovalReason>,
    ) -> Result<
        crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription,
        crate::domain::newsletter::ports::dto::admin_subscription::RemoveError,
    > {
        use crate::domain::newsletter::ports::dto::admin_subscription::RemoveError;
        self.calls.lock().unwrap().push(format!(
            "remove {} {} {}",
            newsletter_id.as_uuid(),
            subscription_id.as_uuid(),
            reason.as_ref().map_or("-", |r| r.as_ref())
        ));
        match &self.outcome {
            AdminSubscriptionOutcome::Shows(shown) => Ok(shown.clone()),
            AdminSubscriptionOutcome::NotFound => Err(RemoveError::NotFound),
            AdminSubscriptionOutcome::Forbidden => Err(RemoveError::Forbidden),
            AdminSubscriptionOutcome::Fails => Err(anyhow::anyhow!(STUB_CAUSE).into()),
        }
    }

    fn unsubscribe_link(
        &self,
        _: &crate::domain::newsletter::entities::subscription::Subscription,
    ) -> String {
        unimplemented!("this test never builds an unsubscribe link")
    }
}

/// Sends `request` to `/api/v1` backed by `service` for Subscriptions and a caller that is an
/// Owner; returns the status and the body as JSON (`Null` when the body is empty).
pub(crate) async fn send_admin_subscriptions(
    service: &StubAdminSubscriptionService,
    request: actix_web::test::TestRequest,
) -> (u16, serde_json::Value) {
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(service.clone()),
        web::Data::new(StubAccessService::owner(Outcome::Succeeds)),
        web::Data::new(UnusedNewsletterService),
        web::Data::new(UnusedPublisherService),
        web::Data::new(UnusedIssueService),
        web::Data::new(UnusedDeadMessageService),
        pending_sign_ups(),
        sign_up_ip_limit(),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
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

        async fn unpublish(
            &self,
            _: &AuthenticatedAccount,
            _: &NewsletterId,
        ) -> Result<Newsletter, UnpublishError> {
            unimplemented!("this test never unpublishes a newsletter")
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

/// A [`DeadMessageServicePort`] for tests that never reach an outbox route.
#[derive(Debug, Clone)]
pub(crate) struct UnusedDeadMessageService;

impl DeadMessageServicePort for UnusedDeadMessageService {
    async fn list_dead(
        &self,
        _: &DeadFilter,
        _: Option<i64>,
        _: u32,
    ) -> Result<Vec<DeadMessage>, anyhow::Error> {
        unimplemented!()
    }

    async fn redrive(
        &self,
        _: AccountId,
        _: &RedriveTarget,
        _: bool,
    ) -> Result<Redriven, anyhow::Error> {
        unimplemented!()
    }
}

/// An [`IssueServicePort`] for tests that never reach an Issue route.
#[derive(Debug, Clone)]
pub(crate) struct UnusedIssueService;

impl IssueServicePort for UnusedIssueService {
    async fn create(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _req: CreateIssue,
    ) -> Result<Issue, CreateIssueError> {
        unimplemented!()
    }

    async fn edit(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
        _expected: crate::domain::newsletter::values::issue_version::IssueVersion,
        _changes: IssueChanges,
    ) -> Result<Issue, EditIssueError> {
        unimplemented!()
    }

    async fn send(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
        _expected: crate::domain::newsletter::values::issue_version::IssueVersion,
    ) -> Result<Issue, crate::domain::newsletter::ports::dto::issue::SendIssueError> {
        unimplemented!()
    }

    async fn cancel(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
    ) -> Result<Issue, crate::domain::newsletter::ports::dto::issue::CancelIssueError> {
        unimplemented!()
    }

    async fn delete(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
    ) -> Result<(), EditIssueError> {
        unimplemented!()
    }

    async fn get(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
    ) -> Result<Issue, GetIssueError> {
        unimplemented!()
    }

    async fn delivery(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _id: &IssueId,
    ) -> Result<crate::domain::newsletter::ports::dto::issue::DeliveryCounts, GetIssueError> {
        unimplemented!()
    }

    async fn list(
        &self,
        _caller: &AuthenticatedAccount,
        _newsletter_id: &NewsletterId,
        _page: Page,
    ) -> Result<Vec<Issue>, GetIssueError> {
        unimplemented!()
    }
}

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

/// How a [`StubNewsletterService`] answers every admin operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewsletterOutcome {
    Succeeds,
    Forbidden,
    /// `restore`: the Publisher may write but must be Verified first.
    NotVerified,
    /// Image uploads: the Publisher may write but must be reviewed first.
    NotReviewed,
    /// `create`: an unreviewed Publisher already owns as many Newsletters as they may.
    LimitReached,
    NotFound,
    NameTaken,
    Deleted,
    AlreadyDeleted,
    NotDeleted,
    PermanentlyDeleted,
    TooLarge,
    Empty,
    NotPending,
    /// The uploaded image is not acceptable, for this reason.
    Invalid(String),
    /// An unexpected failure, whose cause must not reach the client.
    Fails,
}

/// The cause of [`NewsletterOutcome::Fails`], which no response may contain.
pub(crate) const STUB_CAUSE: &str = "connection refused";

/// The Newsletter service for the handler tests.
///
/// It holds `newsletters` in any status: `list_published` and `get_published` answer only the
/// Published ones, as the real service does, and record the [`Page`] asked for in `pages`. With
/// `fails` set, both fail. Images are served from [`StubNewsletterService::CDN`].
///
/// The admin operations answer with `admin`: on `Succeeds`, the Newsletter in `newsletters` they
/// are asked about (or the first one, for `create`), and `upload` for `start_image_upload`;
/// otherwise the error `admin` names, or `Unknown` where it does not apply. `list_for_admins` and
/// `get_for_admins` return Newsletters in any status, as the real service does until a purge
/// removes the Permanently Deleted ones. Each admin call is recorded in `calls`.
#[derive(Debug, Clone)]
pub(crate) struct StubNewsletterService {
    pub newsletters: Vec<Newsletter>,
    pub fails: bool,
    pub admin: NewsletterOutcome,
    pub upload: ImageUpload,
    pub pages: std::sync::Arc<std::sync::Mutex<Vec<Page>>>,
    pub calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    restore_window: RestoreWindow,
}

impl StubNewsletterService {
    pub const CDN: &'static str = "https://cdn.test/media";

    pub fn new(newsletters: Vec<Newsletter>) -> Self {
        Self {
            newsletters,
            fails: false,
            admin: NewsletterOutcome::Succeeds,
            upload: ImageUpload {
                object_key: ObjectKey::new("newsletters/n/icon/u".to_string()).unwrap(),
                url: "https://storage.test/upload".to_string(),
                method: "PUT".to_string(),
                headers: vec![("content-type".to_string(), "image/png".to_string())],
                expires_at: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            },
            pages: Default::default(),
            calls: Default::default(),
            restore_window: RestoreWindow::from_days(30).unwrap(),
        }
    }

    pub fn failing() -> Self {
        Self {
            fails: true,
            ..Self::new(Vec::new())
        }
    }

    /// A service whose admin operations answer with `outcome`, holding `newsletters`.
    pub fn admin(outcome: NewsletterOutcome, newsletters: Vec<Newsletter>) -> Self {
        Self {
            admin: outcome,
            ..Self::new(newsletters)
        }
    }

    pub fn pages(&self) -> Vec<Page> {
        self.pages.lock().unwrap().clone()
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    fn unexpected(&self, operation: &str) -> anyhow::Error {
        if self.admin == NewsletterOutcome::Fails {
            anyhow::anyhow!(STUB_CAUSE)
        } else {
            anyhow::anyhow!("unexpected outcome for {operation}")
        }
    }

    /// Whether the stub holds `id` but `caller` may not manage it, by the domain's own rule: such
    /// a Newsletter is, to them, not there.
    fn hidden_from(&self, caller: &AuthenticatedAccount, id: &NewsletterId) -> bool {
        use crate::domain::newsletter::permission::may_manage;
        self.newsletters
            .iter()
            .any(|n| n.id() == id && !may_manage(caller, n))
    }

    fn found(&self, id: Option<&NewsletterId>) -> Newsletter {
        self.newsletters
            .iter()
            .find(|n| id.is_none_or(|id| n.id() == id))
            .cloned()
            .expect("the stub holds the newsletter the test asks about")
    }
}

impl NewsletterServicePort for StubNewsletterService {
    async fn create(
        &self,
        _: &AuthenticatedAccount,
        req: CreateNewsletter,
    ) -> Result<Newsletter, CreateNewsletterError> {
        self.record(format!(
            "create {} | {}",
            req.name,
            req.description.as_ref()
        ));
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self.found(None)),
            NewsletterOutcome::Forbidden => Err(CreateNewsletterError::Forbidden),
            NewsletterOutcome::LimitReached => Err(CreateNewsletterError::LimitReached),
            NewsletterOutcome::NameTaken => Err(CreateNewsletterError::NameTaken),
            _ => Err(self.unexpected("create").into()),
        }
    }

    async fn update(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        req: UpdateNewsletter,
    ) -> Result<Newsletter, UpdateNewsletterError> {
        self.record(format!(
            "update {} {:?} {:?}",
            id.as_uuid(),
            req.name.as_ref().map(|n| n.to_string()),
            req.description.as_ref().map(|d| d.as_ref().to_string())
        ));
        if self.hidden_from(caller, id) {
            return Err(UpdateNewsletterError::NotFound);
        }
        if caller
            .publisher
            .is_some_and(|standing| !standing.review_status.may_write())
        {
            return Err(UpdateNewsletterError::Forbidden);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self.found(Some(id))),
            NewsletterOutcome::Forbidden => Err(UpdateNewsletterError::Forbidden),
            NewsletterOutcome::NotFound => Err(UpdateNewsletterError::NotFound),
            NewsletterOutcome::NameTaken => Err(UpdateNewsletterError::NameTaken),
            NewsletterOutcome::Deleted => Err(UpdateNewsletterError::Deleted),
            _ => Err(self.unexpected("update").into()),
        }
    }

    async fn publish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, PublishNewsletterError> {
        self.record(format!("publish {}", id.as_uuid()));
        if self.hidden_from(caller, id) {
            return Err(PublishNewsletterError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => {
                let mut newsletter = self.found(Some(id));
                newsletter
                    .publish(AccountId::new(), chrono::Utc::now())
                    .ok();
                Ok(newsletter)
            }
            NewsletterOutcome::Forbidden => Err(PublishNewsletterError::Forbidden),
            NewsletterOutcome::NotFound => Err(PublishNewsletterError::NotFound),
            NewsletterOutcome::Deleted => Err(PublishNewsletterError::Deleted),
            _ => Err(self.unexpected("publish").into()),
        }
    }

    async fn unpublish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, UnpublishError> {
        self.record(format!("unpublish {}", id.as_uuid()));
        if self.hidden_from(caller, id) {
            return Err(UnpublishError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => {
                // The entity decides, as in the real service: a Draft or Deleted one is refused.
                let mut newsletter = self.found(Some(id));
                newsletter
                    .unpublish()
                    .map_err(|_| UnpublishError::NotPublished)?;
                Ok(newsletter)
            }
            NewsletterOutcome::Forbidden => Err(UnpublishError::Forbidden),
            NewsletterOutcome::NotFound => Err(UnpublishError::NotFound),
            _ => Err(self.unexpected("unpublish").into()),
        }
    }

    async fn delete(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, DeleteNewsletterError> {
        self.record(format!("delete {}", id.as_uuid()));
        if self.hidden_from(caller, id) {
            return Err(DeleteNewsletterError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => {
                let mut newsletter = self.found(Some(id));
                newsletter.delete(AccountId::new(), chrono::Utc::now()).ok();
                Ok(newsletter)
            }
            NewsletterOutcome::Forbidden => Err(DeleteNewsletterError::Forbidden),
            NewsletterOutcome::NotFound => Err(DeleteNewsletterError::NotFound),
            NewsletterOutcome::AlreadyDeleted => Err(DeleteNewsletterError::AlreadyDeleted),
            _ => Err(self.unexpected("delete").into()),
        }
    }

    async fn restore(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, RestoreNewsletterError> {
        self.record(format!("restore {}", id.as_uuid()));
        if self.hidden_from(caller, id) {
            return Err(RestoreNewsletterError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self.found(Some(id))),
            NewsletterOutcome::Forbidden => Err(RestoreNewsletterError::Forbidden),
            NewsletterOutcome::NotVerified => Err(RestoreNewsletterError::NotVerified),
            NewsletterOutcome::NotFound => Err(RestoreNewsletterError::NotFound),
            NewsletterOutcome::NotDeleted => Err(RestoreNewsletterError::NotDeleted),
            NewsletterOutcome::PermanentlyDeleted => {
                Err(RestoreNewsletterError::PermanentlyDeleted)
            }
            _ => Err(self.unexpected("restore").into()),
        }
    }

    async fn start_image_upload(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        content_type: ImageContentType,
        size_bytes: u64,
    ) -> Result<ImageUpload, ImageUploadError> {
        self.record(format!(
            "start_image_upload {} {} {} {size_bytes}",
            id.as_uuid(),
            kind.as_str(),
            content_type.as_str()
        ));
        if self.hidden_from(caller, id) {
            return Err(ImageUploadError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self.upload.clone()),
            NewsletterOutcome::Forbidden => Err(ImageUploadError::Forbidden),
            NewsletterOutcome::NotReviewed => Err(ImageUploadError::NotReviewed),
            NewsletterOutcome::NotFound => Err(ImageUploadError::NotFound),
            NewsletterOutcome::Deleted => Err(ImageUploadError::Deleted),
            NewsletterOutcome::TooLarge => Err(ImageUploadError::TooLarge),
            NewsletterOutcome::Empty => Err(ImageUploadError::Empty),
            _ => Err(self.unexpected("start_image_upload").into()),
        }
    }

    async fn confirm_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        key: ObjectKey,
    ) -> Result<Newsletter, ConfirmImageError> {
        self.record(format!(
            "confirm_image {} {} {}",
            id.as_uuid(),
            kind.as_str(),
            key.as_ref()
        ));
        if self.hidden_from(caller, id) {
            return Err(ConfirmImageError::NotFound);
        }
        match &self.admin {
            NewsletterOutcome::Succeeds => Ok(self.found(Some(id))),
            NewsletterOutcome::Forbidden => Err(ConfirmImageError::Forbidden),
            NewsletterOutcome::NotReviewed => Err(ConfirmImageError::NotReviewed),
            NewsletterOutcome::NotFound => Err(ConfirmImageError::NotFound),
            NewsletterOutcome::Deleted => Err(ConfirmImageError::Deleted),
            NewsletterOutcome::NotPending => Err(ConfirmImageError::NotPending),
            NewsletterOutcome::Invalid(reason) => Err(ConfirmImageError::Invalid(reason.clone())),
            _ => Err(self.unexpected("confirm_image").into()),
        }
    }

    async fn remove_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
    ) -> Result<Newsletter, RemoveImageError> {
        self.record(format!("remove_image {} {}", id.as_uuid(), kind.as_str()));
        if self.hidden_from(caller, id) {
            return Err(RemoveImageError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self.found(Some(id))),
            NewsletterOutcome::Forbidden => Err(RemoveImageError::Forbidden),
            NewsletterOutcome::NotFound => Err(RemoveImageError::NotFound),
            NewsletterOutcome::Deleted => Err(RemoveImageError::Deleted),
            _ => Err(self.unexpected("remove_image").into()),
        }
    }

    async fn list_for_admins(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<Vec<Newsletter>, ListNewslettersError> {
        use crate::domain::newsletter::permission::may_manage;
        self.record("list_for_admins".to_string());
        match self.admin {
            NewsletterOutcome::Succeeds => Ok(self
                .newsletters
                .iter()
                .filter(|n| may_manage(caller, n))
                .cloned()
                .collect()),
            _ => Err(self.unexpected("list_for_admins").into()),
        }
    }

    async fn get_for_admins(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, GetNewsletterError> {
        self.record(format!("get_for_admins {}", id.as_uuid()));
        if self.hidden_from(caller, id) {
            return Err(GetNewsletterError::NotFound);
        }
        match self.admin {
            NewsletterOutcome::Succeeds => self
                .newsletters
                .iter()
                .find(|n| n.id() == id)
                .cloned()
                .ok_or(GetNewsletterError::NotFound),
            NewsletterOutcome::NotFound => Err(GetNewsletterError::NotFound),
            _ => Err(self.unexpected("get_for_admins").into()),
        }
    }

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
    /// `invite_admin`: the address belongs to a Publisher Account.
    IsPublisher,
    /// `invite_admin`: the address has an Unverified sign-up whose link is still live.
    SignUpPending,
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
    pub listed: Vec<ListedAccount>,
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
                publisher: None,
            },
            outcome,
            listed: Vec::new(),
            calls: Default::default(),
        }
    }

    pub fn owner(outcome: Outcome) -> Self {
        Self::new(Role::Owner, outcome)
    }

    /// A caller who is an Active Publisher with this Review Status.
    pub fn publisher(review_status: crate::domain::access::values::ReviewStatus) -> Self {
        use crate::domain::access::ports::dto::authenticated_account::PublisherStanding;
        let mut service = Self::new(Role::Publisher, Outcome::Succeeds);
        service.caller.publisher = Some(PublisherStanding { review_status });
        service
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
            Outcome::IsPublisher => Err(InviteAdminError::IsPublisher),
            Outcome::SignUpPending => Err(InviteAdminError::SignUpPending),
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
            Outcome::LastOwner | Outcome::IsPublisher | Outcome::SignUpPending => {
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
            Outcome::AlreadyActive
            | Outcome::LastOwner
            | Outcome::IsPublisher
            | Outcome::SignUpPending => {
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
            Outcome::AlreadyActive | Outcome::IsPublisher | Outcome::SignUpPending => {
                Err(anyhow::anyhow!("unexpected outcome for remove_account").into())
            }
        }
    }

    async fn list_accounts(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<Vec<ListedAccount>, ListAccountsError> {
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
        web::Data::new(UnusedPublisherService),
        web::Data::new(UnusedIssueService),
        web::Data::new(UnusedDeadMessageService),
        pending_sign_ups(),
        sign_up_ip_limit(),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    let json = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// Sends `request` to `/api/v1` backed by `service` for Newsletters and a caller that is an
/// Owner; returns the status and the body as JSON (`Null` when the body is empty).
pub(crate) async fn send_newsletters(
    service: &StubNewsletterService,
    request: actix_web::test::TestRequest,
) -> (u16, serde_json::Value) {
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(UnusedSubscriptionService),
        web::Data::new(StubAccessService::owner(Outcome::Succeeds)),
        web::Data::new(service.clone()),
        web::Data::new(UnusedPublisherService),
        web::Data::new(UnusedIssueService),
        web::Data::new(UnusedDeadMessageService),
        pending_sign_ups(),
        sign_up_ip_limit(),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

/// `request` signed in as the caller of [`send_newsletters`], with a JSON `body` if given.
pub(crate) fn signed_in(
    request: actix_web::test::TestRequest,
    body: Option<&str>,
) -> actix_web::test::TestRequest {
    let request = request.insert_header(("Authorization", StubAccessService::TOKEN));
    match body {
        Some(body) => request
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body.to_string()),
        None => request,
    }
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
        web::Data::new(UnusedPublisherService),
        web::Data::new(UnusedIssueService),
        web::Data::new(UnusedDeadMessageService),
        pending_sign_ups(),
        sign_up_ip_limit(),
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
    let creator = AccountId::new();
    let stamp = || Stamp {
        at: Utc::now(),
        by: AccountId::new(),
    };
    Newsletter::restore_from_storage(
        NewsletterId::new(),
        name.clone(),
        Slug::from_name(&name),
        Description::new("Notes on writing").unwrap(),
        creator,
        creator,
        status,
        (status == NewsletterStatus::Deleted).then_some(NewsletterStatus::Published),
        (status != NewsletterStatus::Draft).then(stamp),
        (status == NewsletterStatus::Deleted).then(stamp),
        icon.map(|k| ObjectKey::new(k.to_string()).unwrap()),
        banner.map(|k| ObjectKey::new(k.to_string()).unwrap()),
    )
}

/// A Newsletter Deleted `days_ago` days ago, by someone, with the default 30 day Restore Window:
/// restorable up to 29 days, Permanently Deleted from 30.
pub(crate) fn deleted_fixture(name: &str, days_ago: i64) -> Newsletter {
    use crate::domain::newsletter::entities::newsletter::Stamp;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::slug::Slug;
    use chrono::{TimeDelta, Utc};

    let name = NewsletterName::new(name).unwrap();
    let creator = AccountId::new();
    let stamp = |at| Stamp {
        at,
        by: AccountId::new(),
    };
    Newsletter::restore_from_storage(
        NewsletterId::new(),
        name.clone(),
        Slug::from_name(&name),
        Description::new("Notes on writing").unwrap(),
        creator,
        creator,
        NewsletterStatus::Deleted,
        Some(NewsletterStatus::Draft),
        None,
        Some(stamp(Utc::now() - TimeDelta::days(days_ago))),
        None,
        None,
    )
}

/// The review operations of [`PublisherServicePort`], each `unimplemented!()`: no route reaches
/// them yet.
macro_rules! unimplemented_publisher_review_operations {
    () => {
        async fn review_queue(
            &self,
            _: &AuthenticatedAccount,
            _: Option<crate::domain::access::values::ReviewStatus>,
            _: Page,
        ) -> Result<
            Vec<crate::domain::access::entities::publisher_profile::PublisherProfile>,
            crate::domain::access::ports::dto::publisher::ReviewQueueError,
        > {
            unimplemented!("this test never lists the review queue")
        }

        async fn get_publisher(
            &self,
            _: &AuthenticatedAccount,
            _: &AccountId,
        ) -> Result<
            crate::domain::access::ports::dto::publisher::PublisherDetail,
            crate::domain::access::ports::dto::publisher::GetPublisherError,
        > {
            unimplemented!("this test never gets a publisher")
        }

        async fn verify(
            &self,
            _: &AuthenticatedAccount,
            _: &AccountId,
            _: u64,
        ) -> Result<
            crate::domain::access::entities::publisher_profile::PublisherProfile,
            crate::domain::access::ports::dto::publisher::ReviewError,
        > {
            unimplemented!("this test never verifies a publisher")
        }

        async fn reject(
            &self,
            _: &AuthenticatedAccount,
            _: &AccountId,
            _: &crate::domain::access::values::Reason,
            _: u64,
        ) -> Result<
            crate::domain::access::entities::publisher_profile::PublisherProfile,
            crate::domain::access::ports::dto::publisher::ReviewError,
        > {
            unimplemented!("this test never rejects a publisher")
        }

        async fn suspend(
            &self,
            _: &AuthenticatedAccount,
            _: &AccountId,
            _: &crate::domain::access::values::Reason,
        ) -> Result<
            crate::domain::access::entities::publisher_profile::PublisherProfile,
            crate::domain::access::ports::dto::publisher::ReviewError,
        > {
            unimplemented!("this test never suspends a publisher")
        }

        async fn reinstate(
            &self,
            _: &AuthenticatedAccount,
            _: &AccountId,
        ) -> Result<
            crate::domain::access::entities::publisher_profile::PublisherProfile,
            crate::domain::access::ports::dto::publisher::ReviewError,
        > {
            unimplemented!("this test never reinstates a publisher")
        }
    };
}

/// A [`PublisherServicePort`] for tests of other resources: every method is `unimplemented!()`.
#[derive(Debug, Clone)]
pub(crate) struct UnusedPublisherService;

impl crate::domain::access::ports::publisher_service::PublisherServicePort
    for UnusedPublisherService
{
    async fn sign_up(
        &self,
        _: &crate::domain::access::ports::dto::publisher::SignUp,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::SignUpError> {
        unimplemented!("this test never signs up")
    }

    async fn verify_email(
        &self,
        _: &crate::domain::access::values::VerificationToken,
        _: &crate::domain::access::values::Password,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::VerifyEmailError> {
        unimplemented!("this test never verifies an email address")
    }

    async fn resend_verification(
        &self,
        _: &EmailAddress,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::ResendVerificationError> {
        unimplemented!("this test never resends a verification")
    }

    async fn get_profile(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ProfileError,
    > {
        unimplemented!("this test never reads a profile")
    }

    async fn update_profile(
        &self,
        _: &AuthenticatedAccount,
        _: crate::domain::access::entities::publisher_profile::ProfileChanges,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ProfileError,
    > {
        unimplemented!("this test never edits a profile")
    }

    async fn request_review(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::RequestReviewError,
    > {
        unimplemented!("this test never requests review")
    }

    unimplemented_publisher_review_operations!();
}

/// How a [`StubPublisherService`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PublisherOutcome {
    Succeeds,
    Forbidden,
    /// `verify_email`: the token is unknown, used or replaced.
    UnknownToken,
    /// `verify_email`: the token has expired.
    Expired,
    /// `update_profile`: other writes kept storing the Profile.
    Conflict,
    /// The review operations: no such Publisher.
    NotFound,
    /// `request_review` and the review operations: the Review Status does not allow it.
    WrongStatus,
    /// `verify` and `reject`: the Profile is no longer the version the Admin viewed.
    Changed,
    /// `request_review`: these fields are missing.
    Missing(Vec<&'static str>),
    /// An unexpected failure, whose cause must not reach the client.
    Fails,
}

/// The Publisher service for the handler tests.
///
/// Sign-up and resend always succeed unless `outcome` is `Fails`, as the real service answers
/// `Ok` whether or not the address has an Account. The other operations answer with `outcome`;
/// on `Succeeds` the Profile operations answer with `profile` (an edit applies its changes to a
/// copy). Each call is recorded in `calls`, never with a password.
///
/// The handlers run sign-up and resend detached from the request, so a test waits for them with
/// [`Self::finished`]. With a `gate` ([`Self::gated`]), sign-up and resend wait for the test to
/// add a permit to it before they finish.
#[derive(Debug, Clone)]
pub(crate) struct StubPublisherService {
    pub outcome: PublisherOutcome,
    pub profile: crate::domain::access::entities::publisher_profile::PublisherProfile,
    /// What `review_queue` lists, in this order: the stub does not sort or filter.
    pub queue: Vec<crate::domain::access::entities::publisher_profile::PublisherProfile>,
    /// What `get_publisher` shows.
    pub detail: crate::domain::access::ports::dto::publisher::PublisherDetail,
    pub calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    /// One permit per sign-up or resend that finished.
    pub done: std::sync::Arc<tokio::sync::Semaphore>,
    /// When set, each sign-up or resend takes a permit from it before finishing.
    pub gate: Option<std::sync::Arc<tokio::sync::Semaphore>>,
}

impl StubPublisherService {
    pub fn new(outcome: PublisherOutcome) -> Self {
        use crate::domain::access::entities::publisher_profile::PublisherProfile;
        use crate::domain::access::ports::dto::publisher::PublisherDetail;
        use crate::domain::access::values::DisplayName;
        let profile = PublisherProfile::new(AccountId::new(), DisplayName::new("Ada").unwrap());
        Self {
            outcome,
            detail: PublisherDetail {
                profile: profile.clone(),
                email: EmailAddress::new("ada@example.com").unwrap(),
                created_at: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
                newsletters: Vec::new(),
            },
            queue: Vec::new(),
            profile,
            calls: Default::default(),
            done: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
            gate: None,
        }
    }

    /// A stub whose sign-ups and resends block until the test adds a permit to the gate.
    pub fn gated(outcome: PublisherOutcome) -> (Self, std::sync::Arc<tokio::sync::Semaphore>) {
        let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let mut stub = Self::new(outcome);
        stub.gate = Some(gate.clone());
        (stub, gate)
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Wait until `n` sign-ups or resends have finished, failing after five seconds.
    pub async fn finished(&self, n: u32) {
        let finished =
            tokio::time::timeout(std::time::Duration::from_secs(5), self.done.acquire_many(n))
                .await
                .expect("the detached service calls did not finish")
                .unwrap();
        finished.forget();
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    /// The end of a sign-up or resend: wait for the gate if there is one, then signal `done`.
    async fn finish_detached(&self) {
        if let Some(gate) = &self.gate {
            gate.acquire().await.unwrap().forget();
        }
        self.done.add_permits(1);
    }

    /// A review operation's answer: the Profile in `now`, or the `outcome`'s refusal.
    fn reviewed(
        &self,
        operation: &str,
        now: crate::domain::access::values::ReviewStatus,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ReviewError,
    > {
        use crate::domain::access::ports::dto::publisher::ReviewError;
        match self.outcome {
            PublisherOutcome::Succeeds => {
                let mut profile = self.profile.clone();
                profile.review_status = now;
                Ok(profile)
            }
            PublisherOutcome::Forbidden => Err(ReviewError::Forbidden),
            PublisherOutcome::NotFound => Err(ReviewError::NotFound),
            PublisherOutcome::WrongStatus => Err(ReviewError::WrongStatus),
            PublisherOutcome::Changed => Err(ReviewError::Changed),
            _ => Err(self.unexpected(operation).into()),
        }
    }

    fn unexpected(&self, operation: &str) -> anyhow::Error {
        if self.outcome == PublisherOutcome::Fails {
            anyhow::anyhow!(STUB_CAUSE)
        } else {
            anyhow::anyhow!("unexpected outcome for {operation}")
        }
    }
}

impl crate::domain::access::ports::publisher_service::PublisherServicePort
    for StubPublisherService
{
    async fn sign_up(
        &self,
        req: &crate::domain::access::ports::dto::publisher::SignUp,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::SignUpError> {
        self.record(format!("sign_up {} {}", req.email, req.display_name));
        self.finish_detached().await;
        match self.outcome {
            PublisherOutcome::Fails => Err(self.unexpected("sign_up").into()),
            _ => Ok(()),
        }
    }

    async fn verify_email(
        &self,
        token: &crate::domain::access::values::VerificationToken,
        _: &crate::domain::access::values::Password,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::VerifyEmailError> {
        use crate::domain::access::ports::dto::publisher::VerifyEmailError;
        self.record(format!("verify_email {}", token.as_ref()));
        match self.outcome {
            PublisherOutcome::Succeeds => Ok(()),
            PublisherOutcome::UnknownToken => Err(VerifyEmailError::UnknownToken),
            PublisherOutcome::Expired => Err(VerifyEmailError::Expired),
            _ => Err(self.unexpected("verify_email").into()),
        }
    }

    async fn resend_verification(
        &self,
        email: &EmailAddress,
    ) -> Result<(), crate::domain::access::ports::dto::publisher::ResendVerificationError> {
        self.record(format!("resend_verification {email}"));
        self.finish_detached().await;
        match self.outcome {
            PublisherOutcome::Fails => Err(self.unexpected("resend_verification").into()),
            _ => Ok(()),
        }
    }

    async fn get_profile(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ProfileError,
    > {
        use crate::domain::access::ports::dto::publisher::ProfileError;
        self.record("get_profile".to_string());
        match self.outcome {
            PublisherOutcome::Succeeds => Ok(self.profile.clone()),
            PublisherOutcome::Forbidden => Err(ProfileError::Forbidden),
            _ => Err(self.unexpected("get_profile").into()),
        }
    }

    async fn update_profile(
        &self,
        _: &AuthenticatedAccount,
        changes: crate::domain::access::entities::publisher_profile::ProfileChanges,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ProfileError,
    > {
        use crate::domain::access::ports::dto::publisher::ProfileError;
        self.record(format!("update_profile {changes:?}"));
        match self.outcome {
            PublisherOutcome::Succeeds => {
                let mut profile = self.profile.clone();
                profile.update(changes, chrono::Utc::now());
                Ok(profile)
            }
            PublisherOutcome::Forbidden => Err(ProfileError::Forbidden),
            PublisherOutcome::Conflict => Err(ProfileError::Conflict),
            _ => Err(self.unexpected("update_profile").into()),
        }
    }

    async fn request_review(
        &self,
        _: &AuthenticatedAccount,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::RequestReviewError,
    > {
        use crate::domain::access::ports::dto::publisher::RequestReviewError;
        self.record("request_review".to_string());
        match &self.outcome {
            PublisherOutcome::Succeeds => {
                let mut profile = self.profile.clone();
                profile.review_status = crate::domain::access::values::ReviewStatus::AwaitingReview;
                Ok(profile)
            }
            PublisherOutcome::Forbidden => Err(RequestReviewError::Forbidden),
            PublisherOutcome::WrongStatus => Err(RequestReviewError::WrongStatus),
            PublisherOutcome::Missing(fields) => Err(RequestReviewError::Missing(fields.clone())),
            _ => Err(self.unexpected("request_review").into()),
        }
    }

    async fn review_queue(
        &self,
        _: &AuthenticatedAccount,
        status: Option<crate::domain::access::values::ReviewStatus>,
        page: Page,
    ) -> Result<
        Vec<crate::domain::access::entities::publisher_profile::PublisherProfile>,
        crate::domain::access::ports::dto::publisher::ReviewQueueError,
    > {
        use crate::domain::access::ports::dto::publisher::ReviewQueueError;
        self.record(format!(
            "review_queue {:?} {} {}",
            status.map(|s| s.as_str()),
            page.number(),
            page.per_page()
        ));
        match self.outcome {
            PublisherOutcome::Succeeds => Ok(self.queue.clone()),
            PublisherOutcome::Forbidden => Err(ReviewQueueError::Forbidden),
            _ => Err(self.unexpected("review_queue").into()),
        }
    }

    async fn get_publisher(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<
        crate::domain::access::ports::dto::publisher::PublisherDetail,
        crate::domain::access::ports::dto::publisher::GetPublisherError,
    > {
        use crate::domain::access::ports::dto::publisher::GetPublisherError;
        self.record(format!("get_publisher {}", id.as_uuid()));
        match self.outcome {
            PublisherOutcome::Succeeds => Ok(self.detail.clone()),
            PublisherOutcome::Forbidden => Err(GetPublisherError::Forbidden),
            PublisherOutcome::NotFound => Err(GetPublisherError::NotFound),
            _ => Err(self.unexpected("get_publisher").into()),
        }
    }

    async fn verify(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
        viewed: u64,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ReviewError,
    > {
        self.record(format!("verify {} {viewed}", id.as_uuid()));
        self.reviewed(
            "verify",
            crate::domain::access::values::ReviewStatus::Verified,
        )
    }

    async fn reject(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
        reason: &crate::domain::access::values::Reason,
        viewed: u64,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ReviewError,
    > {
        self.record(format!(
            "reject {} {} {viewed}",
            id.as_uuid(),
            reason.as_ref()
        ));
        self.reviewed(
            "reject",
            crate::domain::access::values::ReviewStatus::Rejected,
        )
    }

    async fn suspend(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
        reason: &crate::domain::access::values::Reason,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ReviewError,
    > {
        self.record(format!("suspend {} {}", id.as_uuid(), reason.as_ref()));
        self.reviewed(
            "suspend",
            crate::domain::access::values::ReviewStatus::Suspended,
        )
    }

    async fn reinstate(
        &self,
        _: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<
        crate::domain::access::entities::publisher_profile::PublisherProfile,
        crate::domain::access::ports::dto::publisher::ReviewError,
    > {
        self.record(format!("reinstate {}", id.as_uuid()));
        self.reviewed(
            "reinstate",
            crate::domain::access::values::ReviewStatus::Verified,
        )
    }
}

/// What a request to `/api/v1` answered: the status, the headers and the body as JSON (`Null`
/// when the body is not JSON).
pub(crate) struct Answer {
    pub status: u16,
    pub headers: actix_web::http::header::HeaderMap,
    pub body: serde_json::Value,
}

/// The cap on detached sign-ups and resends for tests that never reach it: the base.yaml
/// default.
pub(crate) fn pending_sign_ups() -> actix_web::web::Data<PendingSignUps> {
    actix_web::web::Data::new(PendingSignUps::new(
        std::num::NonZeroUsize::new(32).unwrap(),
    ))
}

/// A per-IP limit on sign-ups and resends for tests that never reach it.
pub(crate) fn sign_up_ip_limit() -> actix_web::web::Data<SignUpIpLimit> {
    actix_web::web::Data::new(SignUpIpLimit::new(
        std::num::NonZeroU32::MAX,
        std::time::Duration::from_secs(60),
        std::num::NonZeroUsize::new(1024).unwrap(),
        crate::inbound::http::publishers::sign_up_ip_limit::ClientIpSource::Peer,
    ))
}

/// Sends `request` to `/api/v1` backed by these services.
pub(crate) async fn send_to<S, A, N, P>(
    subscriptions: S,
    access: A,
    newsletters: N,
    publishers: P,
    request: actix_web::test::TestRequest,
) -> Answer
where
    S: SubscriptionServicePort,
    A: AuthenticationServicePort + AdminServicePort,
    N: NewsletterServicePort,
    P: crate::domain::access::ports::publisher_service::PublisherServicePort,
{
    send_to_capped(
        subscriptions,
        access,
        newsletters,
        publishers,
        pending_sign_ups(),
        request,
    )
    .await
}

/// [`send_to`], with `pending` as the cap on detached sign-ups and resends. Pass clones of one
/// [`PendingSignUps`] to share its permits across requests.
pub(crate) async fn send_to_capped<S, A, N, P>(
    subscriptions: S,
    access: A,
    newsletters: N,
    publishers: P,
    pending: actix_web::web::Data<PendingSignUps>,
    request: actix_web::test::TestRequest,
) -> Answer
where
    S: SubscriptionServicePort,
    A: AuthenticationServicePort + AdminServicePort,
    N: NewsletterServicePort,
    P: crate::domain::access::ports::publisher_service::PublisherServicePort,
{
    send_to_limited(
        subscriptions,
        access,
        newsletters,
        publishers,
        pending,
        sign_up_ip_limit(),
        request,
    )
    .await
}

/// [`send_to_capped`], with `ip_limit` as the per-IP limit on sign-ups and resends. Pass clones
/// of one [`SignUpIpLimit`] to share its windows across requests.
pub(crate) async fn send_to_limited<S, A, N, P>(
    subscriptions: S,
    access: A,
    newsletters: N,
    publishers: P,
    pending: actix_web::web::Data<PendingSignUps>,
    ip_limit: actix_web::web::Data<SignUpIpLimit>,
    request: actix_web::test::TestRequest,
) -> Answer
where
    S: SubscriptionServicePort,
    A: AuthenticationServicePort + AdminServicePort,
    N: NewsletterServicePort,
    P: crate::domain::access::ports::publisher_service::PublisherServicePort,
{
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(subscriptions),
        web::Data::new(access),
        web::Data::new(newsletters),
        web::Data::new(publishers),
        web::Data::new(UnusedIssueService),
        web::Data::new(UnusedDeadMessageService),
        pending,
        ip_limit,
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = test::read_body(response).await;
    Answer {
        status,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    }
}

/// Sends `request` to `/api/v1` backed by `publishers`, signed in (with
/// [`StubAccessService::TOKEN`]) as `access`'s caller.
pub(crate) async fn send_publishers(
    publishers: &StubPublisherService,
    access: &StubAccessService,
    request: actix_web::test::TestRequest,
) -> Answer {
    send_to(
        UnusedSubscriptionService,
        access.clone(),
        UnusedNewsletterService,
        publishers.clone(),
        request,
    )
    .await
}

/// [`send_publishers`], with `pending` as the cap on detached sign-ups and resends.
pub(crate) async fn send_publishers_capped(
    publishers: &StubPublisherService,
    pending: &PendingSignUps,
    request: actix_web::test::TestRequest,
) -> Answer {
    send_to_capped(
        UnusedSubscriptionService,
        StubAccessService::owner(Outcome::Succeeds),
        UnusedNewsletterService,
        publishers.clone(),
        actix_web::web::Data::new(pending.clone()),
        request,
    )
    .await
}

/// [`send_publishers_capped`], with `ip_limit` as the per-IP limit on sign-ups and resends.
pub(crate) async fn send_publishers_limited(
    publishers: &StubPublisherService,
    pending: &PendingSignUps,
    ip_limit: &actix_web::web::Data<SignUpIpLimit>,
    request: actix_web::test::TestRequest,
) -> Answer {
    send_to_limited(
        UnusedSubscriptionService,
        StubAccessService::owner(Outcome::Succeeds),
        UnusedNewsletterService,
        publishers.clone(),
        actix_web::web::Data::new(pending.clone()),
        ip_limit.clone(),
        request,
    )
    .await
}

/// Sends `request` to `/api/v1` backed by `newsletters`, with `access`'s caller.
pub(crate) async fn send_newsletters_as(
    newsletters: &StubNewsletterService,
    access: &StubAccessService,
    request: actix_web::test::TestRequest,
) -> Answer {
    send_to(
        UnusedSubscriptionService,
        access.clone(),
        newsletters.clone(),
        UnusedPublisherService,
        request,
    )
    .await
}

/// A Newsletter in `status` owned by `owner`, for the isolation tests.
pub(crate) fn owned_fixture(name: &str, status: NewsletterStatus, owner: AccountId) -> Newsletter {
    let newsletter = newsletter_fixture(name, status, None, None);
    Newsletter::restore_from_storage(
        *newsletter.id(),
        newsletter.name().clone(),
        newsletter.slug().clone(),
        newsletter.description().clone(),
        owner,
        owner,
        newsletter.status(),
        newsletter.status_before_delete(),
        newsletter.published().copied(),
        newsletter.deleted().copied(),
        None,
        None,
    )
}

/// Sends `request` to `/api/v1` with `issues` behind the Issue routes and `access` deciding who
/// the caller is; every other service is unused.
pub(crate) async fn send_issues_as<A, I>(
    access: &A,
    issues: &I,
    request: actix_web::test::TestRequest,
) -> (u16, serde_json::Value)
where
    A: AuthenticationServicePort + AdminServicePort,
    I: IssueServicePort,
{
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(UnusedSubscriptionService),
        web::Data::new(access.clone()),
        web::Data::new(UnusedNewsletterService),
        web::Data::new(UnusedPublisherService),
        web::Data::new(issues.clone()),
        web::Data::new(UnusedDeadMessageService),
        pending_sign_ups(),
        sign_up_ip_limit(),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

/// Sends `request` to `/api/v1` with `dead_messages` behind the outbox routes and `access`
/// deciding who the caller is; every other service is unused.
pub(crate) async fn send_dead_messages_as<D: DeadMessageServicePort>(
    access: &StubAccessService,
    dead_messages: &D,
    request: actix_web::test::TestRequest,
) -> (u16, serde_json::Value) {
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};

    let app = test::init_service(App::new().service(ApiV1::scope(
        web::Data::new(UnusedSubscriptionService),
        web::Data::new(access.clone()),
        web::Data::new(UnusedNewsletterService),
        web::Data::new(UnusedPublisherService),
        web::Data::new(UnusedIssueService),
        web::Data::new(dead_messages.clone()),
        pending_sign_ups(),
        sign_up_ip_limit(),
    )))
    .await;
    let response = test::call_service(&app, request.to_request()).await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}
