use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use crate::inbound::http::admin::outbox::handlers::redrive::redrive_dto::{
    RedriveRequestDto, RedriveResponseDto,
};
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Makes Dead messages due again. `200` says how many; the relay sends them afterwards.
#[tracing::instrument(name = "Re-drive dead outbox messages request", skip_all)]
pub async fn redrive<D: DeadMessageServicePort>(
    Caller(caller): Caller,
    body: web::Json<RedriveRequestDto>,
    dead_messages: web::Data<D>,
) -> Result<ApiSuccess<RedriveResponseDto>, ApiError> {
    let (target, accept_duplicates) = body.try_into_domain()?;
    let outcome = dead_messages
        .redrive(caller.account.id(), &target, accept_duplicates)
        .await?;

    Ok(ApiSuccess::new(StatusCode::OK, outcome.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::access::values::Role;
    use crate::domain::outbox::values::ids::OutboxMessageId;
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use crate::domain::outbox::values::redrive::{
        DeadFilter, DeadMessage, RedriveTarget, Redriven,
    };
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{
        Outcome, StubAccessService, send_dead_messages_as, signed_in,
    };
    use actix_web::test::TestRequest;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    /// The filter, cursor and limit of one listing.
    type Listing = (DeadFilter, Option<i64>, u32);

    /// Lists one message, re-drives anything, and keeps what it was asked.
    #[derive(Clone, Default)]
    struct StubDeadMessages {
        listed: Arc<Mutex<Vec<Listing>>>,
        redriven: Arc<Mutex<Vec<(RedriveTarget, bool)>>>,
    }

    impl DeadMessageServicePort for StubDeadMessages {
        async fn list_dead(
            &self,
            filter: &DeadFilter,
            before: Option<i64>,
            limit: u32,
        ) -> Result<Vec<DeadMessage>, anyhow::Error> {
            self.listed.lock().unwrap().push((*filter, before, limit));
            Ok(vec![DeadMessage {
                id: OutboxMessageId::new(),
                seq: 41,
                kind: OutboxKind::AdminInvite,
                subject_id: Uuid::new_v4(),
                issue_id: None,
                attempts: 10,
                reason: Some("retries exhausted: status 503".to_string()),
                last_error: None,
                recorded_at: chrono::Utc::now(),
                died_at: Some(chrono::Utc::now()),
                duplicate_safe: true,
            }])
        }

        async fn redrive(
            &self,
            _: AccountId,
            target: &RedriveTarget,
            accept_duplicates: bool,
        ) -> Result<Redriven, anyhow::Error> {
            self.redriven
                .lock()
                .unwrap()
                .push((target.clone(), accept_duplicates));
            Ok(Redriven {
                redriven: 3,
                held_back: 2,
                more: true,
            })
        }
    }

    /// An Admin, not an Owner: both may use these routes.
    async fn send(
        service: &StubDeadMessages,
        request: TestRequest,
        body: Option<&str>,
    ) -> (u16, serde_json::Value) {
        let admin = StubAccessService::new(Role::Admin, Outcome::Succeeds);
        send_dead_messages_as(&admin, service, signed_in(request, body)).await
    }

    async fn redrive_with(service: &StubDeadMessages, body: &str) -> (u16, serde_json::Value) {
        let request = TestRequest::post().uri("/api/v1/admin/outbox/dead/redrive");
        send(service, request, Some(body)).await
    }

    async fn list(service: &StubDeadMessages, query: &str) -> (u16, serde_json::Value) {
        let request = TestRequest::get().uri(&format!("/api/v1/admin/outbox/dead{query}"));
        send(service, request, None).await
    }

    #[actix_web::test]
    async fn a_re_drive_by_ids_holds_duplicates_back_unless_told_otherwise() {
        let service = StubDeadMessages::default();
        let id = Uuid::new_v4();

        let (status, body) = redrive_with(&service, &format!(r#"{{"ids": ["{id}"]}}"#)).await;

        assert_eq!(status, 200, "{body}");
        assert_eq!(
            body["data"],
            serde_json::json!({"redriven": 3, "held_back": 2, "more": true})
        );
        redrive_with(
            &service,
            &format!(r#"{{"ids": ["{id}"], "accept_duplicates": true}}"#),
        )
        .await;
        let target = RedriveTarget::messages(vec![id.into()]).unwrap();
        assert_eq!(
            *service.redriven.lock().unwrap(),
            [(target.clone(), false), (target, true)]
        );
    }

    #[actix_web::test]
    async fn a_re_drive_of_an_issue_is_its_issue_emails() {
        let service = StubDeadMessages::default();
        let issue = Uuid::new_v4();

        let (status, _) = redrive_with(&service, &format!(r#"{{"issue_id": "{issue}"}}"#)).await;

        assert_eq!(status, 200);
        let filter = DeadFilter::new(Some(OutboxKind::NewsletterIssue), Some(issue)).unwrap();
        assert_eq!(
            *service.redriven.lock().unwrap(),
            [(RedriveTarget::matching(filter).unwrap(), false)]
        );
    }

    #[actix_web::test]
    async fn an_unclear_re_drive_is_400_and_re_drives_nothing() {
        let service = StubDeadMessages::default();
        let id = Uuid::new_v4();
        for body in [
            "{}".to_string(),
            r#"{"ids": []}"#.to_string(),
            r#"{"ids": ["nonsense"]}"#.to_string(),
            r#"{"kind": "nonsense"}"#.to_string(),
            format!(r#"{{"ids": ["{id}"], "kind": "admin_invite"}}"#),
            format!(r#"{{"kind": "admin_invite", "issue_id": "{id}"}}"#),
            // A misspelt field must not widen the re-drive.
            format!(r#"{{"kind": "newsletter_issue", "issueid": "{id}"}}"#),
        ] {
            let (status, _) = redrive_with(&service, &body).await;
            assert_eq!(status, 400, "{body}");
        }
        assert!(service.redriven.lock().unwrap().is_empty());
    }

    #[actix_web::test]
    async fn dead_messages_are_listed_with_why_they_died() {
        let service = StubDeadMessages::default();

        let (status, body) = list(&service, "?kind=admin_invite&before=50&limit=5").await;

        assert_eq!(status, 200, "{body}");
        let message = &body["data"][0];
        assert_eq!(message["seq"], 41);
        assert_eq!(message["kind"], "admin_invite");
        assert_eq!(message["reason"], "retries exhausted: status 503");
        assert_eq!(message["duplicate_safe"], true);
        let filter = DeadFilter::new(Some(OutboxKind::AdminInvite), None).unwrap();
        assert_eq!(*service.listed.lock().unwrap(), [(filter, Some(50), 5)]);
    }

    #[actix_web::test]
    async fn a_listing_with_a_bad_query_is_400() {
        let service = StubDeadMessages::default();
        for query in ["?limit=0", "?limit=101", "?kind=nonsense", "?issue_id=x"] {
            let (status, _) = list(&service, query).await;
            assert_eq!(status, 400, "{query}");
        }
        assert!(service.listed.lock().unwrap().is_empty());
    }
}
