use actix_web::{ Responder, HttpResponse};

pub async fn health() -> HttpResponse {
    HttpResponse::Ok().finish()
}
