use crate::domain::access::ports::dto::publisher::GetPublisherError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::admin::handlers::caller::account_id;
use crate::inbound::http::admin::publishers::handlers::dto::publisher_detail_response_dto::PublisherDetailResponseDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<GetPublisherError> for ApiError {
    fn from(e: GetPublisherError) -> Self {
        match e {
            GetPublisherError::Forbidden => Self::Forbidden(e.to_string()),
            GetPublisherError::NotFound => Self::NotFound(e.to_string()),
            GetPublisherError::Unknown(cause) => cause.into(),
        }
    }
}

/// One Publisher with their whole Profile (the legal name only this route shows), their email
/// and their Newsletters.
#[tracing::instrument(name = "Get publisher request", skip_all)]
pub async fn get_publisher<P: PublisherServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<PublisherDetailResponseDto>, ApiError> {
    let id = account_id(&id)?;
    let detail = publisher_service.get_publisher(&caller, &id).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        PublisherDetailResponseDto::from(&detail),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::{LegalName, ReviewStatus};
    use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::shared::ids::NewsletterId;
    use crate::inbound::http::test_support::{
        Answer, Outcome, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, signed_in,
    };
    use actix_web::test::TestRequest;

    async fn get(service: &StubPublisherService, id: &str) -> Answer {
        send_publishers(
            service,
            &StubAccessService::owner(Outcome::Succeeds),
            signed_in(
                TestRequest::get().uri(&format!("/api/v1/admin/publishers/{id}")),
                None,
            ),
        )
        .await
    }

    #[actix_web::test]
    async fn a_publisher_is_shown_with_the_legal_name_email_and_newsletters() {
        let mut service = StubPublisherService::new(PublisherOutcome::Succeeds);
        service.detail.profile.legal_name = Some(LegalName::new("Ada Lovelace").unwrap());
        service.detail.profile.review_status = ReviewStatus::AwaitingReReview;
        service.detail.profile.version = 7;
        let live = NewsletterId::new();
        service.detail.newsletters = vec![
            NewsletterSummary {
                id: live,
                name: NewsletterName::new("Notes").unwrap(),
                status: NewsletterStatus::Published,
                purged: false,
            },
            NewsletterSummary {
                id: NewsletterId::new(),
                name: NewsletterName::new("Gone").unwrap(),
                status: NewsletterStatus::Deleted,
                purged: true,
            },
        ];
        let id = service.detail.profile.account_id.as_uuid();

        let answer = get(&service, &id.to_string()).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        let data = &answer.body["data"];
        assert_eq!(data["id"], id.to_string());
        assert_eq!(data["legal_name"], "Ada Lovelace");
        assert_eq!(data["email"], "ada@example.com");
        assert!(data["created_at"].is_string());
        assert_eq!(data["review_status"], "awaiting_re_review");
        assert_eq!(data["re_review_pending"], false);
        // The Viewed Version a verify or reject must send back.
        assert_eq!(data["version"], 7);
        let newsletters = data["newsletters"].as_array().unwrap();
        assert_eq!(newsletters.len(), 1, "a purged Newsletter is not shown");
        assert_eq!(newsletters[0]["id"], live.as_uuid().to_string());
        assert_eq!(newsletters[0]["name"], "Notes");
        assert_eq!(newsletters[0]["status"], "published");
        assert_eq!(service.calls(), [format!("get_publisher {id}")]);
    }

    #[actix_web::test]
    async fn an_unknown_publisher_or_a_malformed_id_is_404() {
        let service = StubPublisherService::new(PublisherOutcome::NotFound);

        assert_eq!(
            get(&service, &uuid::Uuid::new_v4().to_string())
                .await
                .status,
            404
        );
        assert_eq!(get(&service, "not-a-uuid").await.status, 404);
        assert_eq!(service.calls().len(), 1, "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);

        assert_eq!(
            get(&service, &uuid::Uuid::new_v4().to_string())
                .await
                .status,
            403
        );
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = get(&service, &uuid::Uuid::new_v4().to_string()).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
