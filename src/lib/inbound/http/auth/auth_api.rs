use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::inbound::http::auth::handlers::accept_invite::handler::accept_invite;
use crate::inbound::http::auth::handlers::login::handler::login;
use crate::inbound::http::auth::handlers::logout::handler::logout;
use crate::inbound::http::auth::handlers::refresh::handler::refresh;
use actix_web::Scope;
use actix_web::web::{post, scope};

pub struct AuthApiV1;

impl AuthApiV1 {
    /// Routes for logging in, refreshing, logging out and accepting an invite. Handlers extract
    /// `web::Data<A>`, which [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<A: AuthenticationServicePort>() -> Scope {
        scope("auth")
            .route("/login", post().to(login::<A>))
            .route("/refresh", post().to(refresh::<A>))
            .route("/logout", post().to(logout::<A>))
            .route("/invites/accept", post().to(accept_invite::<A>))
    }
}
