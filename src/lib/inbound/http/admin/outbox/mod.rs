pub mod handlers;

use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use actix_web::Scope;
use actix_web::web::{get, post, scope};
use handlers::list_dead::handler::list_dead;
use handlers::redrive::handler::redrive;

/// The routes for messages that ended Dead, under `/admin/outbox`. Handlers extract
/// `web::Data<D>`, which [`ApiV1::scope`] registers; the admin scope's guard keeps out anyone who
/// is not staff.
///
/// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
pub(crate) fn outbox_routes<D: DeadMessageServicePort>() -> Scope {
    scope("/outbox")
        .route("/dead", get().to(list_dead::<D>))
        .route("/dead/redrive", post().to(redrive::<D>))
}
