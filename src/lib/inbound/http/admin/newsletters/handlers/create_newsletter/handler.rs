use crate::domain::newsletter::ports::dto::newsletter::CreateNewsletterError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::admin::newsletters::handlers::create_newsletter::create_newsletter_request_dto::{
    CreateNewsletterRequestDto, ParseCreateNewsletterHttpRequestError,
};
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<ParseCreateNewsletterHttpRequestError> for ApiError {
    fn from(e: ParseCreateNewsletterHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<CreateNewsletterError> for ApiError {
    fn from(e: CreateNewsletterError) -> Self {
        match e {
            CreateNewsletterError::Forbidden | CreateNewsletterError::LimitReached => {
                Self::Forbidden(e.to_string())
            }
            CreateNewsletterError::NameTaken => Self::Conflict(e.to_string()),
            CreateNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// Creates a Draft Newsletter.
#[tracing::instrument(name = "Create newsletter request", skip_all)]
pub async fn create_newsletter<N: NewsletterServicePort>(
    Caller(caller): Caller,
    request: web::Json<CreateNewsletterRequestDto>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let request = request.try_into_domain()?;
    let newsletter = newsletter_service.create(&caller, request).await?;

    Ok(ApiSuccess::new(
        StatusCode::CREATED,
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

    fn create(body: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri("/api/v1/admin/newsletters"),
            Some(body),
        )
    }

    const VALID: &str = r#"{"name":"Dispatches","description":"Notes from the field"}"#;

    #[actix_web::test]
    async fn creating_returns_201_as_a_draft() {
        let draft = newsletter_fixture("Dispatches", NewsletterStatus::Draft, None, None);
        let service = StubNewsletterService::new(vec![draft]);

        let (status, body) = send_newsletters(&service, create(VALID)).await;

        assert_eq!(status, 201);
        assert_eq!(body["data"]["status"], "draft");
        assert_eq!(body["data"]["name"], "Dispatches");
        assert_eq!(
            service.calls(),
            ["create Dispatches | Notes from the field"]
        );
    }

    #[actix_web::test]
    async fn a_taken_name_is_409() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NameTaken, Vec::new());

        let (status, _) = send_newsletters(&service, create(VALID)).await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn an_invalid_name_or_description_is_400_with_the_reason_and_creates_nothing() {
        let service = StubNewsletterService::new(Vec::new());

        for (body, reason) in [
            (r#"{"name":"  ","description":"d"}"#, "name"),
            (r#"{"name":"n","description":""}"#, "description"),
        ] {
            let (status, response) = send_newsletters(&service, create(body)).await;
            assert_eq!(status, 400, "{body}");
            assert!(response.to_string().contains(reason), "{response}");
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) = send_newsletters(&service, create(VALID)).await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn an_unreviewed_publisher_at_the_cap_gets_403_saying_why() {
        let service = StubNewsletterService::admin(NewsletterOutcome::LimitReached, Vec::new());

        let (status, body) = send_newsletters(&service, create(VALID)).await;

        assert_eq!(status, 403);
        assert_eq!(
            body["data"]["message"],
            "your publisher profile must be reviewed before you can create more newsletters"
        );
    }
}
