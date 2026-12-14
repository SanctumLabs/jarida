use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::subscriptions::handlers::confirm::handler::confirm;
use crate::inbound::http::subscriptions::handlers::unsubscribe::handler::unsubscribe;
use crate::inbound::http::subscriptions::handlers::unsubscribe::one_click::unsubscribe_one_click;
use actix_web::Scope;
use actix_web::web::{get, post, scope};

pub struct SubscriptionsApiV1;

impl SubscriptionsApiV1 {
    /// Routes for Subscriptions. Subscribing is under the Newsletter it is to (`NewslettersApiV1`).
    /// Handlers extract `web::Data<S>`, which [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<S: SubscriptionServicePort>() -> Scope {
        scope("subscriptions")
            .route("/confirm", get().to(confirm::<S>))
            .route("/unsubscribe", post().to(unsubscribe::<S>))
            // RFC 8058: a mailbox provider's one-click POST to the `List-Unsubscribe` URL.
            .route(
                "/unsubscribe/one-click",
                post().to(unsubscribe_one_click::<S>),
            )
    }
}
