//! RFC 8058 one-click Unsubscribe: the request a mailbox provider sends when a reader presses its
//! own "Unsubscribe" button. The provider POSTs `List-Unsubscribe=One-Click` as a form body to
//! the URL in the Issue Email's `List-Unsubscribe` header, so the token travels in that URL.
//!
//! It is the same Unsubscribe as [`unsubscribe`](super::handler::unsubscribe); only the transport
//! differs. Every well-formed request is answered `200` with no body whatever the token turned
//! out to be, so a provider never retries and nobody learns whether a token was ever issued. A
//! failure on our side is still a `500`, because a retry is then what should happen.

use crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_multipart::Multipart;
use actix_web::http::header::CONTENT_TYPE;
use actix_web::{HttpRequest, HttpResponse, web};
use futures_util::StreamExt;
use serde::Deserialize;

/// The field RFC 8058 names, and the one value it allows.
const FIELD: &str = "List-Unsubscribe";
const ONE_CLICK: &str = "One-Click";

/// More than any one-click body needs; a larger one is not a one-click request.
const MAX_BODY_BYTES: usize = 4 * 1024;

/// `?token=...`. Deliberately not `Debug`: the token lets its holder Unsubscribe.
#[derive(Deserialize)]
pub struct OneClickQuery {
    token: String,
}

#[derive(Deserialize)]
struct UrlEncodedBody {
    #[serde(rename = "List-Unsubscribe")]
    list_unsubscribe: String,
}

/// Unsubscribes with the token in the query string, for a mailbox provider's one-click POST.
/// RFC 8058 allows the body as `multipart/form-data` (which it recommends) or
/// `application/x-www-form-urlencoded`; both are accepted. A body without
/// `List-Unsubscribe=One-Click` is a `400`: it is not a one-click request.
#[tracing::instrument(name = "One-click unsubscribe request", skip_all)]
pub async fn unsubscribe_one_click<S: SubscriptionServicePort>(
    request: HttpRequest,
    query: web::Query<OneClickQuery>,
    payload: web::Payload,
    subscription_service: web::Data<S>,
) -> Result<HttpResponse, ApiError> {
    if !is_one_click(&request, payload).await? {
        return Err(ApiError::BadRequest(format!(
            "the body must be {FIELD}={ONE_CLICK}, as a form"
        )));
    }
    // A malformed token cannot have been issued, so it ends nothing, like an unknown one.
    let Ok(token) = UnsubscribeToken::parse(&query.token) else {
        tracing::debug!("one-click unsubscribe with a malformed token");
        return Ok(HttpResponse::Ok().finish());
    };
    match subscription_service.unsubscribe(&token).await {
        Ok(_) => Ok(HttpResponse::Ok().finish()),
        Err(UnsubscribeError::UnknownToken) => {
            tracing::debug!("one-click unsubscribe with an unknown token");
            Ok(HttpResponse::Ok().finish())
        }
        Err(UnsubscribeError::Unknown(cause)) => Err(cause.into()),
    }
}

/// Whether the body is a form whose `List-Unsubscribe` field is `One-Click`.
async fn is_one_click(request: &HttpRequest, payload: web::Payload) -> Result<bool, ApiError> {
    let content_type = request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match essence.as_str() {
        "application/x-www-form-urlencoded" => {
            let Ok(Ok(body)) = payload.to_bytes_limited(MAX_BODY_BYTES).await else {
                return Ok(false);
            };
            Ok(serde_urlencoded::from_bytes::<UrlEncodedBody>(&body)
                .is_ok_and(|form| form.list_unsubscribe == ONE_CLICK))
        }
        "multipart/form-data" => Ok(multipart_is_one_click(request, payload).await),
        _ => Ok(false),
    }
}

/// Reads the multipart fields, at most [`MAX_BODY_BYTES`] in all, looking for
/// `List-Unsubscribe` = `One-Click`. A malformed body is not one-click.
async fn multipart_is_one_click(request: &HttpRequest, payload: web::Payload) -> bool {
    let mut multipart = Multipart::new(request.headers(), payload);
    let mut read = 0usize;
    while let Some(Ok(mut field)) = multipart.next().await {
        let is_ours = field
            .content_disposition()
            .and_then(|d| d.get_name())
            .is_some_and(|name| name == FIELD);
        let mut value = Vec::new();
        while let Some(chunk) = field.next().await {
            let Ok(chunk) = chunk else { return false };
            read += chunk.len();
            if read > MAX_BODY_BYTES {
                return false;
            }
            if is_ours {
                value.extend_from_slice(&chunk);
            }
        }
        if is_ours {
            return value == ONE_CLICK.as_bytes();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        STUB_CAUSE, StubUnsubscribeService, UnsubscribeOutcome, UnusedAccessService,
        UnusedDeadMessageService, UnusedIssueService, UnusedNewsletterService,
        UnusedPublisherService, pending_sign_ups, sign_up_ip_limit,
    };
    use actix_web::{App, test, web};

    fn token() -> String {
        format!(
            "{}.c2lnbmF0dXJl",
            SubscriptionId::new().as_uuid().hyphenated()
        )
    }

    fn ends() -> UnsubscribeOutcome {
        UnsubscribeOutcome::Ends(Unsubscribed {
            newsletter_id: NewsletterId::new(),
            newsletter_name: NewsletterName::new("Weekly Rust").unwrap(),
            status: SubscriptionStatus::Unsubscribed,
        })
    }

    async fn send(service: &StubUnsubscribeService, request: test::TestRequest) -> (u16, String) {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(service.clone()),
            web::Data::new(UnusedAccessService),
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
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// What a mailbox provider sends: the token in the URL, the RFC 8058 form body.
    fn one_click(token: &str, body: &str) -> test::TestRequest {
        test::TestRequest::post()
            .uri(&format!(
                "/api/v1/subscriptions/unsubscribe/one-click?token={token}"
            ))
            .insert_header(("content-type", "application/x-www-form-urlencoded"))
            .set_payload(body.to_string())
    }

    #[actix_web::test]
    async fn a_one_click_post_unsubscribes_with_the_token_in_the_url() {
        let service = StubUnsubscribeService::new(ends());
        let token = token();

        let (status, body) = send(&service, one_click(&token, "List-Unsubscribe=One-Click")).await;

        assert_eq!(status, 200);
        assert_eq!(body, "", "a mailbox provider reads nothing back");
        assert_eq!(service.calls(), vec![token]);
    }

    /// RFC 8058 recommends `multipart/form-data`, so a provider may send that instead.
    #[actix_web::test]
    async fn a_multipart_one_click_post_unsubscribes() {
        let service = StubUnsubscribeService::new(ends());
        let token = token();
        let multipart = |value: &str| {
            test::TestRequest::post()
                .uri(&format!(
                    "/api/v1/subscriptions/unsubscribe/one-click?token={token}"
                ))
                .insert_header(("content-type", "multipart/form-data; boundary=XyZ"))
                .set_payload(format!(
                    "--XyZ\r\nContent-Disposition: form-data; name=\"List-Unsubscribe\"\r\n\r\n\
                     {value}\r\n--XyZ--\r\n"
                ))
        };

        let (status, body) = send(&service, multipart("One-Click")).await;
        assert_eq!(status, 200);
        assert_eq!(body, "");
        assert_eq!(service.calls(), vec![token.clone()]);

        let (status, _) = send(&service, multipart("Two-Click")).await;
        assert_eq!(status, 400);
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn unknown_and_malformed_tokens_are_the_same_200() {
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::UnknownToken);

        let (status, unknown_body) =
            send(&service, one_click(&token(), "List-Unsubscribe=One-Click")).await;
        assert_eq!(status, 200);

        for malformed in ["", "not-a-token", "a.b"] {
            let (status, body) =
                send(&service, one_click(malformed, "List-Unsubscribe=One-Click")).await;
            assert_eq!(status, 200, "{malformed}");
            assert_eq!(body, unknown_body, "{malformed}");
        }
        // Malformed tokens never reach the service.
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn a_request_that_is_not_one_click_unsubscribes_nothing() {
        let service = StubUnsubscribeService::new(ends());
        let token = token();

        for body in ["", "List-Unsubscribe=Two-Click", "unsubscribe=yes"] {
            let (status, _) = send(&service, one_click(&token, body)).await;
            assert!((400..500).contains(&status), "{body}: {status}");
        }
        // No token in the URL.
        let (status, _) = send(
            &service,
            test::TestRequest::post()
                .uri("/api/v1/subscriptions/unsubscribe/one-click")
                .insert_header(("content-type", "application/x-www-form-urlencoded"))
                .set_payload("List-Unsubscribe=One-Click"),
        )
        .await;
        assert_eq!(status, 400);
        // A JSON body, as the page's Unsubscribe sends.
        let (status, _) = send(
            &service,
            test::TestRequest::post()
                .uri(&format!(
                    "/api/v1/subscriptions/unsubscribe/one-click?token={token}"
                ))
                .set_json(serde_json::json!({ "List-Unsubscribe": "One-Click" })),
        )
        .await;
        assert!((400..500).contains(&status), "{status}");

        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_get_never_unsubscribes() {
        let service = StubUnsubscribeService::new(ends());
        let uri = format!(
            "/api/v1/subscriptions/unsubscribe/one-click?token={}",
            token()
        );

        let (status, _) = send(&service, test::TestRequest::get().uri(&uri)).await;

        assert!(status == 404 || status == 405, "{status}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_failure_is_a_500_without_its_cause_so_the_provider_retries() {
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::Fails);

        let (status, body) =
            send(&service, one_click(&token(), "List-Unsubscribe=One-Click")).await;

        assert_eq!(status, 500);
        assert!(!body.contains(STUB_CAUSE), "{body}");
    }
}
