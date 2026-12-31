use crate::domain::newsletter::ports::dto::issue::{
    CancelIssueError, CreateIssueError, EditIssueError, GetIssueError, SendIssueError,
};
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::inbound::http::admin::newsletters::issues::dto::{
    CreateIssueRequestDto, IssueDeliveryResponseDto, IssueResponseDto, ListIssuesRequestDto,
    ParseIssueHttpRequestError, SendIssueRequestDto, UpdateIssueRequestDto,
};
use crate::inbound::http::admin::newsletters::issues::issue_id;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::{HttpResponse, web};

impl From<ParseIssueHttpRequestError> for ApiError {
    fn from(e: ParseIssueHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<CreateIssueError> for ApiError {
    fn from(e: CreateIssueError) -> Self {
        match e {
            CreateIssueError::Forbidden => Self::Forbidden(e.to_string()),
            CreateIssueError::NotFound => Self::NotFound(e.to_string()),
            CreateIssueError::NewsletterDeleted => Self::Conflict(e.to_string()),
            CreateIssueError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<EditIssueError> for ApiError {
    fn from(e: EditIssueError) -> Self {
        match e {
            EditIssueError::Forbidden => Self::Forbidden(e.to_string()),
            EditIssueError::NotFound => Self::NotFound(e.to_string()),
            EditIssueError::NewsletterDeleted
            | EditIssueError::NotDraft(_)
            | EditIssueError::Stale { .. } => Self::Conflict(e.to_string()),
            EditIssueError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<SendIssueError> for ApiError {
    fn from(e: SendIssueError) -> Self {
        match e {
            SendIssueError::Forbidden | SendIssueError::NotOwner => Self::Forbidden(e.to_string()),
            SendIssueError::NotFound => Self::NotFound(e.to_string()),
            SendIssueError::NewsletterDeleted
            | SendIssueError::NewsletterNotPublished
            | SendIssueError::NotDraft(_)
            | SendIssueError::Stale { .. }
            | SendIssueError::MissingPostalAddress(_) => Self::Conflict(e.to_string()),
            SendIssueError::TooLarge(_) => Self::BadRequest(e.to_string()),
            SendIssueError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<CancelIssueError> for ApiError {
    fn from(e: CancelIssueError) -> Self {
        match e {
            CancelIssueError::Forbidden => Self::Forbidden(e.to_string()),
            CancelIssueError::NotFound => Self::NotFound(e.to_string()),
            CancelIssueError::NewsletterDeleted
            | CancelIssueError::NotSent(_)
            | CancelIssueError::NothingPending => Self::Conflict(e.to_string()),
            CancelIssueError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<GetIssueError> for ApiError {
    fn from(e: GetIssueError) -> Self {
        match e {
            GetIssueError::NotFound => Self::NotFound(e.to_string()),
            GetIssueError::Unknown(cause) => cause.into(),
        }
    }
}

/// Writes a Draft Issue.
#[tracing::instrument(name = "Create issue request", skip_all)]
pub async fn create_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    request: web::Json<CreateIssueRequestDto>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueResponseDto>, ApiError> {
    let newsletter = newsletter_id(&id)?;
    let request = request.try_into_domain()?;
    let issue = issue_service.create(&caller, &newsletter, request).await?;
    Ok(ApiSuccess::new(StatusCode::CREATED, (&issue).into()))
}

/// Lists a Newsletter's Issues, newest first.
#[tracing::instrument(name = "List issues request", skip_all)]
pub async fn list_issues<I: IssueServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    query: web::Query<ListIssuesRequestDto>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<Vec<IssueResponseDto>>, ApiError> {
    let newsletter = newsletter_id(&id)?;
    let page = query.try_into_domain()?;
    let issues = issue_service.list(&caller, &newsletter, page).await?;
    Ok(ApiSuccess::new(
        StatusCode::OK,
        issues.iter().map(IssueResponseDto::from).collect(),
    ))
}

/// One Issue.
#[tracing::instrument(name = "Get issue request", skip_all)]
pub async fn get_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueResponseDto>, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    let issue = issue_service.get(&caller, &newsletter, &issue).await?;
    Ok(ApiSuccess::new(StatusCode::OK, (&issue).into()))
}

/// How many of an Issue's emails were delivered, discarded or given up on, and how many are left.
#[tracing::instrument(name = "Get issue delivery request", skip_all)]
pub async fn get_issue_delivery<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueDeliveryResponseDto>, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    let delivery = issue_service.delivery(&caller, &newsletter, &issue).await?;
    Ok(ApiSuccess::new(StatusCode::OK, delivery.into()))
}

/// Edits a Draft's subject or body.
#[tracing::instrument(name = "Update issue request", skip_all)]
pub async fn update_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    request: web::Json<UpdateIssueRequestDto>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueResponseDto>, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    let (expected, changes) = request.try_into_domain()?;
    let issue = issue_service
        .edit(&caller, &newsletter, &issue, expected, changes)
        .await?;
    Ok(ApiSuccess::new(StatusCode::OK, (&issue).into()))
}

/// Sends a Draft: `202 Accepted`, since its Issue Emails go out after the response.
#[tracing::instrument(name = "Send issue request", skip_all)]
pub async fn send_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    request: web::Json<SendIssueRequestDto>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueResponseDto>, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    let expected = request.try_into_domain()?;
    let issue = issue_service
        .send(&caller, &newsletter, &issue, expected)
        .await?;
    Ok(ApiSuccess::new(StatusCode::ACCEPTED, (&issue).into()))
}

/// Cancels an Issue that is Sending, or Sent with emails still pending.
#[tracing::instrument(name = "Cancel issue request", skip_all)]
pub async fn cancel_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    issue_service: web::Data<I>,
) -> Result<ApiSuccess<IssueResponseDto>, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    let issue = issue_service.cancel(&caller, &newsletter, &issue).await?;
    Ok(ApiSuccess::new(StatusCode::OK, (&issue).into()))
}

/// Deletes a Draft.
#[tracing::instrument(name = "Delete issue request", skip_all)]
pub async fn delete_issue<I: IssueServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    issue_service: web::Data<I>,
) -> Result<HttpResponse, ApiError> {
    let (newsletter, issue) = path.into_inner();
    let (newsletter, issue) = (newsletter_id(&newsletter)?, issue_id(&issue)?);
    issue_service.delete(&caller, &newsletter, &issue).await?;
    Ok(HttpResponse::NoContent().finish())
}

#[cfg(test)]
mod tests {
    use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
    use crate::domain::access::values::ReviewStatus;
    use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
    use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
    use crate::domain::newsletter::entities::newsletter::Stamp;
    use crate::domain::newsletter::ports::dto::issue::{
        CancelIssueError, CreateIssue, CreateIssueError, DeliveryCounts, EditIssueError,
        GetIssueError, SendIssueError,
    };
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::newsletter::ports::issue_service::IssueServicePort;
    use crate::domain::newsletter::values::issue_body::IssueBody;
    use crate::domain::newsletter::values::issue_status::IssueStatus;
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{
        Outcome, StubAccessService, send_issues_as, signed_in,
    };
    use actix_web::test::TestRequest;
    use std::sync::{Arc, Mutex};

    /// What every call of the stub answers.
    #[derive(Debug, Clone, Copy)]
    enum Answer {
        Succeeds,
        NotFound,
        Forbidden,
        NotDraft,
        Stale,
        NotOwner,
        NotPublished,
    }

    #[derive(Clone)]
    struct StubIssueService {
        answer: Answer,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl StubIssueService {
        fn new(answer: Answer) -> Self {
            Self {
                answer,
                calls: Arc::default(),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn record(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }

        fn issue(newsletter_id: &NewsletterId, subject: &IssueSubject, body: &IssueBody) -> Issue {
            Issue::draft(
                *newsletter_id,
                subject.clone(),
                body.clone(),
                Stamp {
                    at: chrono::Utc::now(),
                    by: AccountId::new(),
                },
            )
        }

        fn edit_error(&self) -> Option<EditIssueError> {
            match self.answer {
                Answer::Succeeds => None,
                Answer::NotFound => Some(EditIssueError::NotFound),
                Answer::Forbidden => Some(EditIssueError::Forbidden),
                Answer::NotDraft => Some(EditIssueError::NotDraft(IssueStatus::Sent)),
                Answer::Stale => Some(EditIssueError::Stale {
                    expected: 1,
                    current: 2,
                }),
                Answer::NotOwner | Answer::NotPublished => {
                    unreachable!("edits are never refused this way")
                }
            }
        }

        fn send_error(&self) -> Option<SendIssueError> {
            match self.answer {
                Answer::Succeeds => None,
                Answer::NotFound => Some(SendIssueError::NotFound),
                Answer::Forbidden => Some(SendIssueError::Forbidden),
                Answer::NotDraft => Some(SendIssueError::NotDraft(IssueStatus::Sent)),
                Answer::Stale => Some(SendIssueError::Stale {
                    expected: 1,
                    current: 2,
                }),
                Answer::NotOwner => Some(SendIssueError::NotOwner),
                Answer::NotPublished => Some(SendIssueError::NewsletterNotPublished),
            }
        }
    }

    impl IssueServicePort for StubIssueService {
        async fn create(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            req: CreateIssue,
        ) -> Result<Issue, CreateIssueError> {
            self.record(format!(
                "create {} {}",
                newsletter_id.as_uuid(),
                req.subject.as_ref()
            ));
            match self.answer {
                Answer::NotFound => Err(CreateIssueError::NotFound),
                Answer::Forbidden => Err(CreateIssueError::Forbidden),
                _ => Ok(Self::issue(newsletter_id, &req.subject, &req.body)),
            }
        }

        async fn edit(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            id: &IssueId,
            expected: crate::domain::newsletter::values::issue_version::IssueVersion,
            changes: IssueChanges,
        ) -> Result<Issue, EditIssueError> {
            self.record(format!(
                "edit {} v{} {:?} {:?}",
                id.as_uuid(),
                expected.get(),
                changes.subject.as_ref().map(AsRef::<str>::as_ref),
                changes.body.as_ref().map(AsRef::<str>::as_ref)
            ));
            match self.edit_error() {
                Some(e) => Err(e),
                None => Ok(Self::issue(
                    newsletter_id,
                    &changes
                        .subject
                        .unwrap_or_else(|| IssueSubject::new("Kept").unwrap()),
                    &IssueBody::new("Kept").unwrap(),
                )),
            }
        }

        async fn send(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            id: &IssueId,
            expected: crate::domain::newsletter::values::issue_version::IssueVersion,
        ) -> Result<Issue, SendIssueError> {
            self.record(format!("send {} v{}", id.as_uuid(), expected.get()));
            match self.send_error() {
                Some(e) => Err(e),
                None => Ok(Self::issue(
                    newsletter_id,
                    &IssueSubject::new("First").unwrap(),
                    &IssueBody::new("Hello").unwrap(),
                )),
            }
        }

        async fn cancel(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<Issue, CancelIssueError> {
            self.record(format!("cancel {}", id.as_uuid()));
            match self.answer {
                Answer::NotFound => Err(CancelIssueError::NotFound),
                Answer::Forbidden => Err(CancelIssueError::Forbidden),
                Answer::NotDraft => Err(CancelIssueError::NotSent(IssueStatus::Draft)),
                _ => Ok(Self::issue(
                    newsletter_id,
                    &IssueSubject::new("First").unwrap(),
                    &IssueBody::new("Hello").unwrap(),
                )),
            }
        }

        async fn delete(
            &self,
            _caller: &AuthenticatedAccount,
            _newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<(), EditIssueError> {
            self.record(format!("delete {}", id.as_uuid()));
            self.edit_error().map_or(Ok(()), Err)
        }

        async fn get(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<Issue, GetIssueError> {
            self.record(format!("get {}", id.as_uuid()));
            match self.answer {
                Answer::NotFound => Err(GetIssueError::NotFound),
                _ => Ok(Self::issue(
                    newsletter_id,
                    &IssueSubject::new("First").unwrap(),
                    &IssueBody::new("Hello").unwrap(),
                )),
            }
        }

        async fn delivery(
            &self,
            _caller: &AuthenticatedAccount,
            _newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<DeliveryCounts, GetIssueError> {
            self.record(format!("delivery {}", id.as_uuid()));
            match self.answer {
                Answer::NotFound => Err(GetIssueError::NotFound),
                _ => Ok(DeliveryCounts {
                    audience: 10,
                    pending: 1,
                    delivered: 6,
                    discarded: 2,
                    dead: 1,
                }),
            }
        }

        async fn list(
            &self,
            _caller: &AuthenticatedAccount,
            newsletter_id: &NewsletterId,
            page: Page,
        ) -> Result<Vec<Issue>, GetIssueError> {
            self.record(format!(
                "list {} {} {}",
                newsletter_id.as_uuid(),
                page.number(),
                page.per_page()
            ));
            match self.answer {
                Answer::NotFound => Err(GetIssueError::NotFound),
                _ => Ok(vec![Self::issue(
                    newsletter_id,
                    &IssueSubject::new("First").unwrap(),
                    &IssueBody::new("Hello").unwrap(),
                )]),
            }
        }
    }

    const ADMIN: &str = "/api/v1/admin/newsletters";
    const PUBLISHER: &str = "/api/v1/publisher/newsletters";

    fn request(method: &str, uri: &str, body: Option<&str>) -> TestRequest {
        signed_in(
            TestRequest::default()
                .method(method.parse().unwrap())
                .uri(uri),
            body,
        )
    }

    async fn as_owner(service: &StubIssueService, req: TestRequest) -> (u16, serde_json::Value) {
        send_issues_as(&StubAccessService::owner(Outcome::Succeeds), service, req).await
    }

    async fn as_publisher(
        service: &StubIssueService,
        req: TestRequest,
    ) -> (u16, serde_json::Value) {
        send_issues_as(
            &StubAccessService::publisher(ReviewStatus::Verified),
            service,
            req,
        )
        .await
    }

    #[actix_web::test]
    async fn an_issues_delivery_is_counted_under_both_scopes() {
        let (newsletter, issue) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        for base in [ADMIN, PUBLISHER] {
            for (answer, expected) in [(Answer::Succeeds, 200), (Answer::NotFound, 404)] {
                let service = StubIssueService::new(answer);
                let uri = format!("{base}/{newsletter}/issues/{issue}/delivery");
                let req = request("GET", &uri, None);
                let (status, body) = if base == ADMIN {
                    as_owner(&service, req).await
                } else {
                    as_publisher(&service, req).await
                };

                assert_eq!(status, expected, "{base}: {body}");
                assert_eq!(service.calls(), [format!("delivery {issue}")]);
                if expected == 200 {
                    assert_eq!(
                        body["data"],
                        serde_json::json!({
                            "audience": 10, "pending": 1, "delivered": 6, "discarded": 2, "dead": 1
                        })
                    );
                }
            }
        }
    }

    #[actix_web::test]
    async fn creating_answers_201_with_the_draft_under_both_scopes() {
        let newsletter = uuid::Uuid::new_v4();
        for base in [ADMIN, PUBLISHER] {
            let service = StubIssueService::new(Answer::Succeeds);
            let req = request(
                "POST",
                &format!("{base}/{newsletter}/issues"),
                Some(r##"{"subject": "First", "body": "# Hello"}"##),
            );
            let (status, body) = if base == ADMIN {
                as_owner(&service, req).await
            } else {
                as_publisher(&service, req).await
            };

            assert_eq!(status, 201, "{base}: {body}");
            assert_eq!(body["data"]["status"], "draft");
            assert_eq!(body["data"]["subject"], "First");
            assert_eq!(body["data"]["body"], "# Hello");
            assert_eq!(body["data"]["newsletter_id"], newsletter.to_string());
            assert_eq!(service.calls(), [format!("create {newsletter} First")]);
        }
    }

    #[actix_web::test]
    async fn an_invalid_body_is_400_and_reaches_no_service() {
        let service = StubIssueService::new(Answer::Succeeds);
        let (status, body) = as_owner(
            &service,
            request(
                "POST",
                &format!("{ADMIN}/{}/issues", uuid::Uuid::new_v4()),
                Some(r#"{"subject": "a\tb", "body": "Hello"}"#),
            ),
        )
        .await;

        assert_eq!(status, 400, "{body}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn listing_passes_the_page_asked_for() {
        let service = StubIssueService::new(Answer::Succeeds);
        let newsletter = uuid::Uuid::new_v4();
        let (status, body) = as_publisher(
            &service,
            request(
                "GET",
                &format!("{PUBLISHER}/{newsletter}/issues?page=2&per_page=5"),
                None,
            ),
        )
        .await;

        assert_eq!(status, 200, "{body}");
        assert_eq!(body["data"].as_array().unwrap().len(), 1);
        assert_eq!(service.calls(), [format!("list {newsletter} 2 5")]);
    }

    #[actix_web::test]
    async fn editing_passes_only_the_fields_present() {
        let service = StubIssueService::new(Answer::Succeeds);
        let issue = uuid::Uuid::new_v4();
        let (status, _) = as_owner(
            &service,
            request(
                "PATCH",
                &format!("{ADMIN}/{}/issues/{issue}", uuid::Uuid::new_v4()),
                Some(r#"{"version": 4, "subject": "Renamed"}"#),
            ),
        )
        .await;

        assert_eq!(status, 200);
        assert_eq!(
            service.calls(),
            [format!("edit {issue} v4 Some(\"Renamed\") None")]
        );
    }

    #[actix_web::test]
    async fn an_edit_without_the_version_it_read_is_400_and_reaches_no_service() {
        let service = StubIssueService::new(Answer::Succeeds);
        let one = format!(
            "{ADMIN}/{}/issues/{}",
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4()
        );
        for body in [
            r#"{"subject": "Renamed"}"#,
            r#"{"version": 0, "subject": "Renamed"}"#,
        ] {
            let (status, _) = as_owner(&service, request("PATCH", &one, Some(body))).await;
            assert_eq!(status, 400, "{body}");
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn deleting_answers_204() {
        let service = StubIssueService::new(Answer::Succeeds);
        let issue = uuid::Uuid::new_v4();
        let (status, _) = as_owner(
            &service,
            request(
                "DELETE",
                &format!("{ADMIN}/{}/issues/{issue}", uuid::Uuid::new_v4()),
                None,
            ),
        )
        .await;

        assert_eq!(status, 204);
        assert_eq!(service.calls(), [format!("delete {issue}")]);
    }

    #[actix_web::test]
    async fn refusals_map_to_their_status_codes() {
        let newsletter = uuid::Uuid::new_v4();
        let issue = uuid::Uuid::new_v4();
        let one = format!("{ADMIN}/{newsletter}/issues/{issue}");
        for (answer, expected) in [
            (Answer::NotFound, 404),
            (Answer::Forbidden, 403),
            (Answer::NotDraft, 409),
            (Answer::Stale, 409),
        ] {
            let service = StubIssueService::new(answer);
            let (status, body) = as_owner(
                &service,
                request("PATCH", &one, Some(r#"{"version": 1, "body": "x"}"#)),
            )
            .await;
            assert_eq!(status, expected, "{answer:?}: {body}");
            let (status, _) = as_owner(&service, request("DELETE", &one, None)).await;
            assert_eq!(status, expected, "{answer:?}");
        }
    }

    #[actix_web::test]
    async fn sending_answers_202_and_passes_the_version_read() {
        let service = StubIssueService::new(Answer::Succeeds);
        let issue = uuid::Uuid::new_v4();
        let send = |scope: &str| {
            request(
                "POST",
                &format!("{scope}/{}/issues/{issue}/send", uuid::Uuid::new_v4()),
                Some(r#"{"version": 4}"#),
            )
        };
        let (status, body) = as_owner(&service, send(ADMIN)).await;
        assert_eq!(status, 202, "{body}");
        let (status, body) = as_publisher(&service, send(PUBLISHER)).await;
        assert_eq!(status, 202, "{body}");
        assert_eq!(
            service.calls(),
            [format!("send {issue} v4"), format!("send {issue} v4")]
        );
    }

    #[actix_web::test]
    async fn a_send_without_the_version_it_read_is_400_and_reaches_no_service() {
        let service = StubIssueService::new(Answer::Succeeds);
        let uri = format!(
            "{ADMIN}/{}/issues/{}/send",
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4()
        );
        for body in ["{}", r#"{"version": 0}"#] {
            let (status, _) = as_owner(&service, request("POST", &uri, Some(body))).await;
            assert_eq!(status, 400, "{body}");
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn send_refusals_map_to_their_status_codes() {
        let uri = format!(
            "{ADMIN}/{}/issues/{}/send",
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4()
        );
        for (answer, expected) in [
            (Answer::NotFound, 404),
            (Answer::Forbidden, 403),
            (Answer::NotOwner, 403),
            (Answer::NotDraft, 409),
            (Answer::Stale, 409),
            (Answer::NotPublished, 409),
        ] {
            let service = StubIssueService::new(answer);
            let (status, body) =
                as_owner(&service, request("POST", &uri, Some(r#"{"version": 1}"#))).await;
            assert_eq!(status, expected, "{answer:?}: {body}");
        }
    }

    #[actix_web::test]
    async fn cancelling_answers_200_and_refusals_map_to_their_status_codes() {
        let issue = uuid::Uuid::new_v4();
        let uri = format!("{ADMIN}/{}/issues/{issue}/cancel", uuid::Uuid::new_v4());
        for (answer, expected) in [
            (Answer::Succeeds, 200),
            (Answer::NotFound, 404),
            (Answer::Forbidden, 403),
            (Answer::NotDraft, 409),
        ] {
            let service = StubIssueService::new(answer);
            let (status, body) = as_owner(&service, request("POST", &uri, None)).await;
            assert_eq!(status, expected, "{answer:?}: {body}");
            assert_eq!(service.calls(), [format!("cancel {issue}")]);
        }
    }

    #[actix_web::test]
    async fn a_malformed_issue_id_is_404_and_reaches_no_service() {
        let service = StubIssueService::new(Answer::Succeeds);
        let (status, _) = as_owner(
            &service,
            request(
                "GET",
                &format!("{ADMIN}/{}/issues/not-a-uuid", uuid::Uuid::new_v4()),
                None,
            ),
        )
        .await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_publisher_cannot_reach_the_admin_issue_routes() {
        let service = StubIssueService::new(Answer::Succeeds);
        let (status, _) = as_publisher(
            &service,
            request(
                "GET",
                &format!("{ADMIN}/{}/issues", uuid::Uuid::new_v4()),
                None,
            ),
        )
        .await;

        assert_eq!(status, 403);
        assert!(service.calls().is_empty());
    }
}
