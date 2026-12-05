use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::auth::guard::publishers_only;
use crate::inbound::http::publisher::newsletters_api::PublisherNewslettersApiV1;
use crate::inbound::http::publishers::handlers::get_profile::handler::get_profile;
use crate::inbound::http::publishers::handlers::request_review::handler::request_review;
use crate::inbound::http::publishers::handlers::update_profile::handler::update_profile;
use actix_web::dev::HttpServiceFactory;
use actix_web::middleware::from_fn;
use actix_web::web::{get, patch, post, scope};

pub struct PublisherApiV1;

impl PublisherApiV1 {
    /// Routes for the signed-in Publisher: their Publisher Profile and their own Newsletters.
    /// Handlers extract `web::Data<N>` and `web::Data<P>`, which [`ApiV1::scope`] registers.
    ///
    /// The whole scope is guarded: every request is authenticated before routing, and anyone who
    /// is not a Publisher (an Owner or Admin) gets `403`, whatever route they ask for.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<
        A: AuthenticationServicePort,
        N: NewsletterServicePort,
        P: PublisherServicePort,
        I: IssueServicePort,
    >() -> impl HttpServiceFactory + 'static {
        scope("publisher")
            .wrap(from_fn(publishers_only::<A, _>))
            .route("/profile", get().to(get_profile::<P>))
            .route("/profile", patch().to(update_profile::<P>))
            .route("/profile/review", post().to(request_review::<P>))
            .service(PublisherNewslettersApiV1::routes::<N, I>())
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::{ReviewStatus, Role};
    use crate::inbound::http::test_support::{
        Outcome, PublisherOutcome, StubAccessService, StubPublisherService, send_publishers,
        signed_in,
    };
    use actix_web::test::TestRequest;

    fn profile_routes() -> Vec<TestRequest> {
        vec![
            TestRequest::get().uri("/api/v1/publisher/profile"),
            TestRequest::patch()
                .uri("/api/v1/publisher/profile")
                .insert_header(("Content-Type", "application/json"))
                .set_payload(r#"{"legal_name": "Ada Lovelace"}"#),
            TestRequest::post().uri("/api/v1/publisher/profile/review"),
        ]
    }

    #[actix_web::test]
    async fn profile_routes_need_a_publisher() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        // No token, or a refused one: 401.
        for request in profile_routes() {
            let answer = send_publishers(
                &service,
                &StubAccessService::publisher(ReviewStatus::Verified),
                request,
            )
            .await;
            assert_eq!(answer.status, 401);
        }
        for request in profile_routes() {
            let answer = send_publishers(
                &service,
                &StubAccessService::publisher(ReviewStatus::Verified),
                request.insert_header(("Authorization", "Bearer refused")),
            )
            .await;
            assert_eq!(answer.status, 401);
        }
        // Staff: 403.
        for role in [Role::Owner, Role::Admin] {
            for request in profile_routes() {
                let answer = send_publishers(
                    &service,
                    &StubAccessService::new(role, Outcome::Succeeds),
                    signed_in(request, None),
                )
                .await;
                assert_eq!(answer.status, 403, "{role:?}");
                assert_eq!(
                    answer.body["data"]["message"],
                    "only a publisher can do this"
                );
            }
        }
        assert!(service.calls().is_empty(), "{:?}", service.calls());

        // A Publisher, whatever their Review Status: through to the service.
        for status in [ReviewStatus::NotSubmitted, ReviewStatus::Suspended] {
            let answer = send_publishers(
                &service,
                &StubAccessService::publisher(status),
                signed_in(TestRequest::get().uri("/api/v1/publisher/profile"), None),
            )
            .await;
            assert_eq!(answer.status, 200, "{status:?}");
        }
    }
}
