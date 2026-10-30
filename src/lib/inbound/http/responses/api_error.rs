use crate::inbound::http::responses::api_response_body::ApiResponseBody;
use actix_web::HttpResponse;
use actix_web::http::StatusCode;
use actix_web::web::Json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    InternalServerError(String),
    UnprocessableEntity(String),
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self::InternalServerError(e.to_string())
    }
}

// impl IntoResponse for ApiError {
//     fn into_response(self) -> HttpResponse {
//         use ApiError::*;
//
//         match self {
//             InternalServerError(e) => {
//                 tracing::error!("{}", e);
//                 HttpResponse::InternalServerError()
//                     .body(
//                         Json(ApiResponseBody::new_error(
//                         StatusCode::INTERNAL_SERVER_ERROR,
//                         "Internal server error".to_string(),
//                     )))
//             }
//             UnprocessableEntity(message) => (
//                 HttpResponse::UnprocessableEntity()
//                     .body(
//                         Json(ApiResponseBody::new_error(
//                             StatusCode::UNPROCESSABLE_ENTITY,
//                             message
//                         ))
//                     )
//             )
//         }
//     }
// }
