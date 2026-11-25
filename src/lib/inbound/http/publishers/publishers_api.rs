use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::resend_verification::handler::resend_verification;
use crate::inbound::http::publishers::handlers::sign_up::handler::sign_up;
use crate::inbound::http::publishers::handlers::verify_email::handler::verify_email;
use actix_web::Scope;
use actix_web::web::{post, scope};

pub struct PublishersApiV1;

impl PublishersApiV1 {
    /// The public routes for becoming a Publisher: sign-up, email verification and resending the
    /// verification link. Handlers extract `web::Data<P>`, which [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<P: PublisherServicePort>() -> Scope {
        scope("publishers")
            .route("/sign-up", post().to(sign_up::<P>))
            .route("/verify-email", post().to(verify_email::<P>))
            .route("/resend-verification", post().to(resend_verification::<P>))
    }
}
