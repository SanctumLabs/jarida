use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::body::BoxBody;
use actix_web::http::StatusCode;
use actix_web::{HttpRequest, HttpResponse, Responder};
use serde::Serialize;

/// A successful handler response: the status code plus the data wrapped in an [`ApiResponseBody`].
#[derive(Debug, PartialEq)]
pub struct ApiSuccess<T: Serialize + PartialEq>(StatusCode, ApiResponseBody<T>);

impl<T: Serialize + PartialEq> ApiSuccess<T> {
    pub(crate) fn new(status: StatusCode, data: T) -> Self {
        ApiSuccess(status, ApiResponseBody::new(status, data))
    }
}

impl<T: Serialize + PartialEq> Responder for ApiSuccess<T> {
    type Body = BoxBody;

    fn respond_to(self, _req: &HttpRequest) -> HttpResponse<Self::Body> {
        HttpResponse::build(self.0).json(self.1)
    }
}
