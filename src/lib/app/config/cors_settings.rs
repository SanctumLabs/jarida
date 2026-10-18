use serde::Deserialize;
use actix_cors::Cors;
use actix_web::http;

/// Cross-Origin Resource Sharing (CORS) policy settings.
#[derive(Debug, Deserialize, Clone)]
pub struct CorsSettings {
    pub allowed_origins: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub supports_credentials: bool,
    pub max_age: usize,
}

impl CorsSettings {
    /// Builds an actix-cors [`Cors`] middleware from these settings.
    pub fn build_cors(&self) -> Cors {
        let mut cors = Cors::default();

        for origin in &self.allowed_origins {
            cors = cors.allowed_origin(origin);
        }

        cors = cors.allowed_methods(
            self.allowed_methods.iter().map(|m| m.as_str())
        );

        for header in &self.allowed_headers {
            cors = cors.allowed_header(
                http::header::HeaderName::from_bytes(header.as_bytes())
                    .expect("Invalid header name"),
            );
        }

        if self.supports_credentials {
            cors = cors.supports_credentials();
        }

        cors.max_age(self.max_age)
    }
}