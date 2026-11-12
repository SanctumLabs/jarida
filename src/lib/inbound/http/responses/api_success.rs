use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::body::BoxBody;
use actix_web::http::StatusCode;
use actix_web::http::header::{CacheControl, CacheDirective, PRAGMA};
use actix_web::{HttpRequest, HttpResponse, Responder};
use serde::Serialize;

/// A successful handler response: the status code plus the data wrapped in an [`ApiResponseBody`].
#[derive(Debug, PartialEq)]
pub struct ApiSuccess<T: Serialize + PartialEq> {
    status: StatusCode,
    body: ApiResponseBody<T>,
    /// The body carries credentials, so no cache may keep it.
    no_store: bool,
}

impl<T: Serialize + PartialEq> ApiSuccess<T> {
    pub(crate) fn new(status: StatusCode, data: T) -> Self {
        ApiSuccess {
            status,
            body: ApiResponseBody::new(status, data),
            no_store: false,
        }
    }

    /// Marks the response as one no cache may store (`Cache-Control: no-store`, and
    /// `Pragma: no-cache` for HTTP/1.0 caches), as a response carrying tokens must be.
    pub(crate) fn no_store(mut self) -> Self {
        self.no_store = true;
        self
    }
}

impl<T: Serialize + PartialEq> Responder for ApiSuccess<T> {
    type Body = BoxBody;

    fn respond_to(self, _req: &HttpRequest) -> HttpResponse<Self::Body> {
        let mut response = HttpResponse::build(self.status);
        if self.no_store {
            response
                .insert_header(CacheControl(vec![CacheDirective::NoStore]))
                .insert_header((PRAGMA, "no-cache"));
        }
        response.json(self.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::http::header::CACHE_CONTROL;
    use actix_web::test::TestRequest;

    #[test]
    fn a_plain_success_says_nothing_about_caching() {
        let request = TestRequest::default().to_http_request();

        let response = ApiSuccess::new(StatusCode::OK, "data").respond_to(&request);

        assert!(response.headers().get(CACHE_CONTROL).is_none());
        assert!(response.headers().get(PRAGMA).is_none());
    }
}
