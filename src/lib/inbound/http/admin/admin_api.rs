use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use crate::inbound::http::admin::handlers::invite_admin::handler::invite_admin;
use crate::inbound::http::admin::handlers::list_accounts::handler::list_accounts;
use crate::inbound::http::admin::handlers::me::handler::me;
use crate::inbound::http::admin::handlers::remove_account::handler::remove_account;
use crate::inbound::http::admin::handlers::resend_invite::handler::resend_invite;
use crate::inbound::http::admin::handlers::revoke_invite::handler::revoke_invite;
use crate::inbound::http::admin::newsletters::issues::issue_routes;
use crate::inbound::http::admin::newsletters::newsletter_routes;
use crate::inbound::http::admin::outbox::outbox_routes;
use crate::inbound::http::admin::publishers::publisher_routes;
use crate::inbound::http::admin::subscriptions::handlers::lookup_subscription::handler::lookup_subscription;
use crate::inbound::http::admin::subscriptions::handlers::remove_subscription::handler::remove_subscription;
use crate::inbound::http::auth::guard::staff_only;
use actix_web::dev::HttpServiceFactory;
use actix_web::middleware::from_fn;
use actix_web::web::{delete, get, post, scope};

pub struct AdminApiV1;

impl AdminApiV1 {
    /// Routes for Owners and Admins, for managing Accounts, Newsletters and Subscriptions.
    /// Handlers extract `web::Data<A>`, `web::Data<N>`, `web::Data<S>`, `web::Data<P>` and `web::Data<D>`, which [`ApiV1::scope`] registers: this
    /// scope is mounted inside it, so it needs no app data of its own.
    ///
    /// The whole scope is guarded: every request is authenticated before routing, and anyone who
    /// is not staff (a Publisher) gets `403`, whatever route they ask for.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<
        A: AuthenticationServicePort + AdminServicePort,
        N: NewsletterServicePort,
        S: SubscriptionServicePort,
        P: PublisherServicePort,
        I: IssueServicePort,
        D: DeadMessageServicePort,
    >() -> impl HttpServiceFactory + 'static {
        scope("admin")
            .wrap(from_fn(staff_only::<A, _>))
            .route("/me", get().to(me))
            .route("/accounts", get().to(list_accounts::<A>))
            .route("/accounts", post().to(invite_admin::<A>))
            .route("/accounts/{id}/invite", post().to(resend_invite::<A>))
            .route("/accounts/{id}/invite", delete().to(revoke_invite::<A>))
            .route("/accounts/{id}", delete().to(remove_account::<A>))
            .service(publisher_routes::<P>())
            .service(outbox_routes::<D>())
            .service(
                issue_routes::<I>(newsletter_routes::<N>(scope("/newsletters")))
                    .route(
                        "/{id}/subscriptions/lookup",
                        post().to(lookup_subscription::<S>),
                    )
                    .route(
                        "/{id}/subscriptions/{subscription_id}/removal",
                        post().to(remove_subscription::<S>),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::ReviewStatus;
    use crate::inbound::http::test_support::{
        AdminSubscriptionOutcome, StubAccessService, StubAdminSubscriptionService,
        StubNewsletterService, UnusedPublisherService, send_to, signed_in,
    };
    use actix_web::test::TestRequest;

    /// Every admin route, with a body each would accept.
    fn admin_routes() -> Vec<(&'static str, String, Option<&'static str>)> {
        let id = uuid::Uuid::new_v4();
        let other = uuid::Uuid::new_v4();
        let base = "/api/v1/admin";
        let newsletters = format!("{base}/newsletters");
        vec![
            ("GET", format!("{base}/me"), None),
            ("GET", format!("{base}/accounts"), None),
            (
                "POST",
                format!("{base}/accounts"),
                Some(r#"{"email": "new@example.com"}"#),
            ),
            ("POST", format!("{base}/accounts/{id}/invite"), None),
            ("DELETE", format!("{base}/accounts/{id}/invite"), None),
            ("DELETE", format!("{base}/accounts/{id}"), None),
            ("GET", newsletters.clone(), None),
            (
                "POST",
                newsletters.clone(),
                Some(r#"{"name": "N", "description": "D"}"#),
            ),
            ("GET", format!("{newsletters}/{id}"), None),
            (
                "PATCH",
                format!("{newsletters}/{id}"),
                Some(r#"{"name": "N"}"#),
            ),
            ("DELETE", format!("{newsletters}/{id}"), None),
            ("POST", format!("{newsletters}/{id}/publish"), None),
            ("POST", format!("{newsletters}/{id}/unpublish"), None),
            ("POST", format!("{newsletters}/{id}/restore"), None),
            (
                "POST",
                format!("{newsletters}/{id}/images/icon/uploads"),
                Some(r#"{"content_type": "image/png", "size_bytes": 10}"#),
            ),
            (
                "POST",
                format!("{newsletters}/{id}/images/icon"),
                Some(r#"{"object_key": "k"}"#),
            ),
            ("DELETE", format!("{newsletters}/{id}/images/icon"), None),
            (
                "POST",
                format!("{newsletters}/{id}/subscriptions/lookup"),
                Some(r#"{"email": "s@example.com"}"#),
            ),
            (
                "POST",
                format!("{newsletters}/{id}/subscriptions/{other}/removal"),
                Some("{}"),
            ),
            ("GET", format!("{base}/publishers"), None),
            ("GET", format!("{base}/publishers/{id}"), None),
            ("POST", format!("{base}/publishers/{id}/verify"), None),
            (
                "POST",
                format!("{base}/publishers/{id}/reject"),
                Some(r#"{"reason": "Not enough detail"}"#),
            ),
            (
                "POST",
                format!("{base}/publishers/{id}/suspend"),
                Some(r#"{"reason": "Complaints"}"#),
            ),
            ("POST", format!("{base}/publishers/{id}/reinstate"), None),
            ("GET", format!("{base}/outbox/dead"), None),
            (
                "POST",
                format!("{base}/outbox/dead/redrive"),
                Some(r#"{"kind": "admin_invite"}"#),
            ),
            // A path that names no route is refused too: the guard runs before routing.
            ("GET", format!("{base}/no-such-route"), None),
        ]
    }

    #[actix_web::test]
    async fn publisher_tokens_are_refused_on_admin_routes() {
        let subscriptions = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::NotFound);
        let newsletters = StubNewsletterService::new(Vec::new());
        for status in [
            ReviewStatus::NotSubmitted,
            ReviewStatus::Verified,
            ReviewStatus::Suspended,
        ] {
            let publisher = StubAccessService::publisher(status);
            for (method, uri, body) in admin_routes() {
                let request = signed_in(
                    TestRequest::default()
                        .method(method.parse().unwrap())
                        .uri(&uri),
                    body,
                );

                let answer = send_to(
                    subscriptions.clone(),
                    publisher.clone(),
                    newsletters.clone(),
                    UnusedPublisherService,
                    request,
                )
                .await;

                assert_eq!(answer.status, 403, "{status:?} {method} {uri}");
                assert_eq!(
                    answer.body["data"]["message"],
                    "only an owner or admin can do this"
                );
            }
            assert!(publisher.calls().is_empty(), "{:?}", publisher.calls());
        }
        assert!(newsletters.calls().is_empty(), "{:?}", newsletters.calls());
        assert!(
            subscriptions.calls().is_empty(),
            "{:?}",
            subscriptions.calls()
        );
    }
}
