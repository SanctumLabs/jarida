use actix_web::{ Responder, HttpResponse};

pub async fn liveness() -> impl Responder {
    HttpResponse::Ok()
}
