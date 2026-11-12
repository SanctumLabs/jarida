use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::inbound::http::admin::handlers::invite_admin::handler::invite_admin;
use crate::inbound::http::admin::handlers::list_accounts::handler::list_accounts;
use crate::inbound::http::admin::handlers::me::handler::me;
use crate::inbound::http::admin::handlers::remove_account::handler::remove_account;
use crate::inbound::http::admin::handlers::resend_invite::handler::resend_invite;
use crate::inbound::http::admin::handlers::revoke_invite::handler::revoke_invite;
use actix_web::Scope;
use actix_web::web::{delete, get, post, scope};

pub struct AdminApiV1;

impl AdminApiV1 {
    /// Routes for the signed-in Account and for managing Accounts. Handlers extract
    /// `web::Data<A>`, which [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<A: AuthenticationServicePort + AdminServicePort>() -> Scope {
        scope("admin")
            .route("/me", get().to(me::<A>))
            .route("/accounts", get().to(list_accounts::<A>))
            .route("/accounts", post().to(invite_admin::<A>))
            .route("/accounts/{id}/invite", post().to(resend_invite::<A>))
            .route("/accounts/{id}/invite", delete().to(revoke_invite::<A>))
            .route("/accounts/{id}", delete().to(remove_account::<A>))
    }
}
