use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::admin::handlers::invite_admin::handler::invite_admin;
use crate::inbound::http::admin::handlers::list_accounts::handler::list_accounts;
use crate::inbound::http::admin::handlers::me::handler::me;
use crate::inbound::http::admin::handlers::remove_account::handler::remove_account;
use crate::inbound::http::admin::handlers::resend_invite::handler::resend_invite;
use crate::inbound::http::admin::handlers::revoke_invite::handler::revoke_invite;
use crate::inbound::http::admin::newsletters::handlers::confirm_image::handler::confirm_image;
use crate::inbound::http::admin::newsletters::handlers::create_newsletter::handler::create_newsletter;
use crate::inbound::http::admin::newsletters::handlers::delete_newsletter::handler::delete_newsletter;
use crate::inbound::http::admin::newsletters::handlers::get_newsletter::handler::get_newsletter;
use crate::inbound::http::admin::newsletters::handlers::list_newsletters::handler::list_newsletters;
use crate::inbound::http::admin::newsletters::handlers::publish_newsletter::handler::publish_newsletter;
use crate::inbound::http::admin::newsletters::handlers::remove_image::handler::remove_image;
use crate::inbound::http::admin::newsletters::handlers::restore_newsletter::handler::restore_newsletter;
use crate::inbound::http::admin::newsletters::handlers::start_image_upload::handler::start_image_upload;
use crate::inbound::http::admin::newsletters::handlers::update_newsletter::handler::update_newsletter;
use crate::inbound::http::admin::subscriptions::handlers::lookup_subscription::handler::lookup_subscription;
use crate::inbound::http::admin::subscriptions::handlers::remove_subscription::handler::remove_subscription;
use actix_web::Scope;
use actix_web::web::{delete, get, patch, post, scope};

pub struct AdminApiV1;

impl AdminApiV1 {
    /// Routes for the signed-in Account, for managing Accounts, Newsletters and Subscriptions.
    /// Handlers extract `web::Data<A>`, `web::Data<N>` and `web::Data<S>`, which [`ApiV1::scope`] registers: this
    /// scope is mounted inside it, so it needs no app data of its own.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<
        A: AuthenticationServicePort + AdminServicePort,
        N: NewsletterServicePort,
        S: SubscriptionServicePort,
    >() -> Scope {
        scope("admin")
            .route("/me", get().to(me::<A>))
            .route("/accounts", get().to(list_accounts::<A>))
            .route("/accounts", post().to(invite_admin::<A>))
            .route("/accounts/{id}/invite", post().to(resend_invite::<A>))
            .route("/accounts/{id}/invite", delete().to(revoke_invite::<A>))
            .route("/accounts/{id}", delete().to(remove_account::<A>))
            .service(
                scope("/newsletters")
                    .route("", get().to(list_newsletters::<A, N>))
                    .route("", post().to(create_newsletter::<A, N>))
                    .route("/{id}", get().to(get_newsletter::<A, N>))
                    .route("/{id}", patch().to(update_newsletter::<A, N>))
                    .route("/{id}", delete().to(delete_newsletter::<A, N>))
                    .route("/{id}/publish", post().to(publish_newsletter::<A, N>))
                    .route("/{id}/restore", post().to(restore_newsletter::<A, N>))
                    .route(
                        "/{id}/images/{kind}/uploads",
                        post().to(start_image_upload::<A, N>),
                    )
                    .route("/{id}/images/{kind}", post().to(confirm_image::<A, N>))
                    .route("/{id}/images/{kind}", delete().to(remove_image::<A, N>))
                    .route(
                        "/{id}/subscriptions/lookup",
                        post().to(lookup_subscription::<A, S>),
                    )
                    .route(
                        "/{id}/subscriptions/{subscription_id}/removal",
                        post().to(remove_subscription::<A, S>),
                    ),
            )
    }
}
