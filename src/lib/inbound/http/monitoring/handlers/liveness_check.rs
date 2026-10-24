use actix_web::{HttpResponse, Responder};

pub async fn liveness() -> impl Responder {
    HttpResponse::Ok()
}
