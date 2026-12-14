use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::newsletters::issues::issue_routes;
use crate::inbound::http::admin::newsletters::newsletter_routes;
use actix_web::Scope;
use actix_web::web::scope;

pub struct PublisherNewslettersApiV1;

impl PublisherNewslettersApiV1 {
    /// A Publisher's own Newsletters: the same handlers as the admin Newsletter routes, mounted
    /// inside the Publisher scope, whose guard lets only Publishers in. The service sees a
    /// Publisher caller, so it shows them only the Newsletters they own (any other is `404`) and
    /// lets them do only what their Review Status allows.
    pub fn routes<N: NewsletterServicePort, I: IssueServicePort>() -> Scope {
        issue_routes::<I>(newsletter_routes::<N>(scope("/newsletters")))
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::ReviewStatus;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, Outcome, StubAccessService, StubNewsletterService, owned_fixture,
        send_newsletters_as, signed_in,
    };
    use actix_web::test::TestRequest;

    const BASE: &str = "/api/v1/publisher/newsletters";

    /// Every route under a Newsletter's `{id}`, with a body each would accept.
    fn routes(id: &str) -> Vec<(&'static str, String, Option<&'static str>)> {
        vec![
            ("GET", format!("{BASE}/{id}"), None),
            (
                "PATCH",
                format!("{BASE}/{id}"),
                Some(r#"{"name": "Renamed"}"#),
            ),
            ("DELETE", format!("{BASE}/{id}"), None),
            ("POST", format!("{BASE}/{id}/publish"), None),
            ("POST", format!("{BASE}/{id}/unpublish"), None),
            ("POST", format!("{BASE}/{id}/restore"), None),
            (
                "POST",
                format!("{BASE}/{id}/images/icon/uploads"),
                Some(r#"{"content_type": "image/png", "size_bytes": 10}"#),
            ),
            (
                "POST",
                format!("{BASE}/{id}/images/icon"),
                Some(r#"{"object_key": "newsletters/x/icon/y"}"#),
            ),
            ("DELETE", format!("{BASE}/{id}/images/icon"), None),
        ]
    }

    fn request(method: &str, uri: &str, body: Option<&str>) -> TestRequest {
        signed_in(
            TestRequest::default()
                .method(method.parse().unwrap())
                .uri(uri),
            body,
        )
    }

    #[actix_web::test]
    async fn a_publisher_gets_404_for_another_publishers_newsletter() {
        let publisher = StubAccessService::publisher(ReviewStatus::Verified);
        let someone_else = StubAccessService::publisher(ReviewStatus::Verified);
        let theirs = owned_fixture(
            "Theirs",
            NewsletterStatus::Published,
            someone_else.caller.account.id(),
        );
        let id = theirs.id().as_uuid().to_string();
        let service = StubNewsletterService::new(vec![theirs]);

        for (method, uri, body) in routes(&id) {
            let answer =
                send_newsletters_as(&service, &publisher, request(method, &uri, body)).await;
            assert_eq!(answer.status, 404, "{method} {uri}: {}", answer.body);
        }

        let listed = send_newsletters_as(&service, &publisher, request("GET", BASE, None)).await;
        assert_eq!(listed.status, 200);
        assert_eq!(listed.body["data"], serde_json::json!([]));
    }

    #[actix_web::test]
    async fn a_publisher_reaches_their_own_newsletter() {
        let publisher = StubAccessService::publisher(ReviewStatus::Verified);
        let theirs = owned_fixture(
            "Mine",
            NewsletterStatus::Published,
            publisher.caller.account.id(),
        );
        let id = theirs.id().as_uuid().to_string();
        let service = StubNewsletterService::new(vec![theirs]);

        let got = send_newsletters_as(
            &service,
            &publisher,
            request("GET", &format!("{BASE}/{id}"), None),
        )
        .await;
        assert_eq!(got.status, 200, "{}", got.body);

        let unpublished = send_newsletters_as(
            &service,
            &publisher,
            request("POST", &format!("{BASE}/{id}/unpublish"), None),
        )
        .await;
        assert_eq!(unpublished.status, 200, "{}", unpublished.body);
        assert_eq!(unpublished.body["data"]["status"], "unpublished");

        let listed = send_newsletters_as(&service, &publisher, request("GET", BASE, None)).await;
        assert_eq!(listed.body["data"][0]["id"], id);
    }

    #[actix_web::test]
    async fn a_suspended_publishers_token_cannot_write() {
        let publisher = StubAccessService::publisher(ReviewStatus::Suspended);
        let theirs = owned_fixture(
            "Mine",
            NewsletterStatus::Published,
            publisher.caller.account.id(),
        );
        let id = theirs.id().as_uuid().to_string();
        let service = StubNewsletterService::new(vec![theirs]);

        let answer = send_newsletters_as(
            &service,
            &publisher,
            request(
                "PATCH",
                &format!("{BASE}/{id}"),
                Some(r#"{"name": "Renamed"}"#),
            ),
        )
        .await;

        assert_eq!(answer.status, 403, "{}", answer.body);
        // They can still read.
        let got = send_newsletters_as(
            &service,
            &publisher,
            request("GET", &format!("{BASE}/{id}"), None),
        )
        .await;
        assert_eq!(got.status, 200, "{}", got.body);
    }

    #[actix_web::test]
    async fn a_publisher_who_may_not_publish_is_told_to_get_verified() {
        let publisher = StubAccessService::publisher(ReviewStatus::NotSubmitted);
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());
        let id = uuid::Uuid::new_v4();

        let answer = send_newsletters_as(
            &service,
            &publisher,
            request("POST", &format!("{BASE}/{id}/publish"), None),
        )
        .await;

        assert_eq!(answer.status, 403);
        assert_eq!(
            answer.body["data"]["message"],
            "your publisher profile must be verified first"
        );
    }

    #[actix_web::test]
    async fn staff_tokens_are_refused_on_publisher_newsletter_routes() {
        let id = uuid::Uuid::new_v4().to_string();
        let service = StubNewsletterService::new(Vec::new());
        for staff in [
            StubAccessService::owner(Outcome::Succeeds),
            StubAccessService::new(
                crate::domain::access::values::Role::Admin,
                Outcome::Succeeds,
            ),
        ] {
            let mut every = routes(&id);
            every.push(("GET", BASE.to_string(), None));
            every.push((
                "POST",
                BASE.to_string(),
                Some(r#"{"name": "N", "description": "D"}"#),
            ));
            for (method, uri, body) in every {
                let answer =
                    send_newsletters_as(&service, &staff, request(method, &uri, body)).await;
                assert_eq!(answer.status, 403, "{method} {uri}");
                assert_eq!(
                    answer.body["data"]["message"],
                    "only a publisher can do this"
                );
            }
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn publisher_newsletter_routes_without_a_token_are_401() {
        let id = uuid::Uuid::new_v4().to_string();
        let service = StubNewsletterService::new(Vec::new());
        let publisher = StubAccessService::publisher(ReviewStatus::Verified);

        for (method, uri, _) in routes(&id) {
            let anonymous = TestRequest::default()
                .method(method.parse().unwrap())
                .uri(&uri);
            let answer = send_newsletters_as(&service, &publisher, anonymous).await;
            assert_eq!(answer.status, 401, "{method} {uri}");
        }
        assert!(service.calls().is_empty());
    }
}
