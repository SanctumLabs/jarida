pub mod handlers;

use crate::domain::access::ports::publisher_service::PublisherServicePort;
use actix_web::Scope;
use actix_web::web::{get, post, scope};
use handlers::get_publisher::handler::get_publisher;
use handlers::reinstate::handler::reinstate;
use handlers::reject::handler::reject;
use handlers::review_queue::handler::review_queue;
use handlers::suspend::handler::suspend;
use handlers::verify::handler::verify;

/// The Admin review routes for Publishers, under `/admin/publishers`. Handlers extract
/// `web::Data<P>`, which [`ApiV1::scope`] registers; the admin scope's guard keeps out anyone who
/// is not staff.
///
/// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
pub(crate) fn publisher_routes<P: PublisherServicePort>() -> Scope {
    scope("/publishers")
        .route("", get().to(review_queue::<P>))
        .route("/{id}", get().to(get_publisher::<P>))
        .route("/{id}/verify", post().to(verify::<P>))
        .route("/{id}/reject", post().to(reject::<P>))
        .route("/{id}/suspend", post().to(suspend::<P>))
        .route("/{id}/reinstate", post().to(reinstate::<P>))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::{ReviewStatus, Role};
    use crate::inbound::http::test_support::{
        Outcome, PublisherOutcome, StubAccessService, StubPublisherService, send_publishers,
        signed_in,
    };
    use actix_web::test::TestRequest;

    fn review_routes() -> Vec<TestRequest> {
        let id = uuid::Uuid::new_v4();
        let base = "/api/v1/admin/publishers";
        let reason = r#"{"reason": "Not enough detail"}"#;
        vec![
            TestRequest::get().uri(base),
            TestRequest::get().uri(&format!("{base}/{id}")),
            TestRequest::post().uri(&format!("{base}/{id}/verify")),
            TestRequest::post()
                .uri(&format!("{base}/{id}/reject"))
                .insert_header(("Content-Type", "application/json"))
                .set_payload(reason),
            TestRequest::post()
                .uri(&format!("{base}/{id}/suspend"))
                .insert_header(("Content-Type", "application/json"))
                .set_payload(reason),
            TestRequest::post().uri(&format!("{base}/{id}/reinstate")),
        ]
    }

    #[actix_web::test]
    async fn a_publisher_token_is_403_on_review_routes() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        for status in [
            ReviewStatus::NotSubmitted,
            ReviewStatus::Verified,
            ReviewStatus::Suspended,
        ] {
            for request in review_routes() {
                let answer = send_publishers(
                    &service,
                    &StubAccessService::publisher(status),
                    signed_in(request, None),
                )
                .await;

                assert_eq!(answer.status, 403, "{status:?}: {}", answer.body);
            }
        }
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn review_routes_without_a_token_are_401() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        for request in review_routes() {
            let answer = send_publishers(
                &service,
                &StubAccessService::new(Role::Owner, Outcome::Succeeds),
                request,
            )
            .await;

            assert_eq!(answer.status, 401);
        }
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }
}
