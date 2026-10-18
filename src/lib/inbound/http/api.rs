use actix_web::{web, Scope};

pub struct ApiV1;

impl ApiV1 {
    pub fn routes() -> Scope {
        web::scope("/api/v1")
    }
}
