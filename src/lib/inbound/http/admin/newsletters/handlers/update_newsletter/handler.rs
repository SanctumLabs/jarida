use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::UpdateNewsletterError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::admin::newsletters::handlers::update_newsletter::update_newsletter_request_dto::{
    ParseUpdateNewsletterHttpRequestError, UpdateNewsletterRequestDto,
};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<ParseUpdateNewsletterHttpRequestError> for ApiError {
    fn from(e: ParseUpdateNewsletterHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<UpdateNewsletterError> for ApiError {
    fn from(e: UpdateNewsletterError) -> Self {
        match e {
            UpdateNewsletterError::Forbidden => Self::Forbidden(e.to_string()),
            UpdateNewsletterError::NotFound => Self::NotFound(e.to_string()),
            UpdateNewsletterError::NameTaken | UpdateNewsletterError::Deleted => {
                Self::Conflict(e.to_string())
            }
            UpdateNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// Changes the Newsletter Name and Description of a Newsletter.
#[tracing::instrument(name = "Update newsletter request", skip_all)]
pub async fn update_newsletter<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    request: web::Json<UpdateNewsletterRequestDto>,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = newsletter_id(&id)?;
    let request = request.try_into_domain()?;
    let newsletter = newsletter_service.update(&caller, &id, request).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        AdminNewsletterResponseDto::new(&newsletter, newsletter_service.as_ref(), Utc::now()),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, StubNewsletterService, newsletter_fixture, send_newsletters, signed_in,
    };
    use actix_web::test::TestRequest;

    fn patch(id: &str, body: &str) -> TestRequest {
        signed_in(
            TestRequest::patch().uri(&format!("/api/v1/admin/newsletters/{id}")),
            Some(body),
        )
    }

    #[actix_web::test]
    async fn updating_returns_200_and_passes_only_the_fields_present() {
        let draft = newsletter_fixture("Drafty", NewsletterStatus::Draft, None, None);
        let id = draft.id().as_uuid();
        let service = StubNewsletterService::new(vec![draft]);

        let (status, body) =
            send_newsletters(&service, patch(&id.to_string(), r#"{"name":"Renamed"}"#)).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["id"], id.to_string());
        assert_eq!(
            service.calls(),
            [format!("update {id} Some(\"Renamed\") None")]
        );
    }

    /// An empty PATCH is not a bad request: the service answers it with the unchanged Newsletter.
    #[actix_web::test]
    async fn an_empty_patch_returns_200_and_passes_no_fields() {
        let draft = newsletter_fixture("Drafty", NewsletterStatus::Draft, None, None);
        let id = draft.id().as_uuid();
        let service = StubNewsletterService::new(vec![draft]);

        let (status, body) = send_newsletters(&service, patch(&id.to_string(), "{}")).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["name"], "Drafty");
        assert_eq!(service.calls(), [format!("update {id} None None")]);
    }

    #[actix_web::test]
    async fn a_taken_name_or_a_deleted_newsletter_is_409() {
        for outcome in [NewsletterOutcome::NameTaken, NewsletterOutcome::Deleted] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, _) = send_newsletters(
                &service,
                patch(&uuid::Uuid::new_v4().to_string(), r#"{"name":"x"}"#),
            )
            .await;

            assert_eq!(status, 409, "{outcome:?}");
        }
    }

    #[actix_web::test]
    async fn an_unknown_newsletter_is_404() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotFound, Vec::new());

        let (status, _) = send_newsletters(
            &service,
            patch(&uuid::Uuid::new_v4().to_string(), r#"{"name":"x"}"#),
        )
        .await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn an_invalid_name_is_400_and_changes_nothing() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, body) = send_newsletters(
            &service,
            patch(&uuid::Uuid::new_v4().to_string(), r#"{"name":""}"#),
        )
        .await;

        assert_eq!(status, 400);
        assert!(body.to_string().contains("name"), "{body}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) = send_newsletters(
            &service,
            patch(&uuid::Uuid::new_v4().to_string(), r#"{"name":"x"}"#),
        )
        .await;

        assert_eq!(status, 403);
    }
}
