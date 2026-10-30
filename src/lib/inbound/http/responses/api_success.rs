use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::http::StatusCode;
use actix_web::web::Json;
// use actix_web::response::{IntoResponse, Response};
use serde::Serialize;

#[derive(Debug)]
pub struct ApiSuccess<T: Serialize + PartialEq>(StatusCode, Json<ApiResponseBody<T>>);

impl<T> PartialEq for ApiSuccess<T>
where
    T: Serialize + PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1.0 == other.1.0
    }
}

impl<T: Serialize + PartialEq> ApiSuccess<T> {
    pub(crate) fn new(status: StatusCode, data: T) -> Self {
        ApiSuccess(status, Json(ApiResponseBody::new(status, data)))
    }
}

// impl<T: Serialize + PartialEq> IntoResponse for ApiSuccess<T> {
//     fn into_response(self) -> Response {
//         (self.0, self.1).into_response()
//     }
// }
