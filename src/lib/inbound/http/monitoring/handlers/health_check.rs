use actix_web::{HttpResponse, Responder};

pub async fn health() -> HttpResponse {
    HttpResponse::Ok().finish()
}
