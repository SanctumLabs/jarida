use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::resend_verification::handler::resend_verification;
use crate::inbound::http::publishers::handlers::sign_up::handler::sign_up;
use crate::inbound::http::publishers::handlers::verify_email::handler::verify_email;
use crate::inbound::http::publishers::sign_up_ip_limit::limit_per_ip;
use actix_web::Scope;
use actix_web::middleware::from_fn;
use actix_web::web::{post, resource, scope};

pub struct PublishersApiV1;

impl PublishersApiV1 {
    /// The public routes for becoming a Publisher: sign-up, email verification and resending the
    /// verification link. Handlers extract `web::Data<P>`, which [`ApiV1::scope`] registers.
    /// Sign-up and resend are wrapped in the per-IP limit, which runs before their extractors.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<P: PublisherServicePort>() -> Scope {
        scope("publishers")
            .service(
                resource("/sign-up")
                    .wrap(from_fn(limit_per_ip))
                    .route(post().to(sign_up::<P>)),
            )
            .route("/verify-email", post().to(verify_email::<P>))
            .service(
                resource("/resend-verification")
                    .wrap(from_fn(limit_per_ip))
                    .route(post().to(resend_verification::<P>)),
            )
    }
}
