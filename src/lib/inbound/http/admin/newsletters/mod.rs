pub mod handlers;
pub mod issues;

use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use actix_web::Scope;
use actix_web::web::{delete, get, patch, post};
use handlers::confirm_image::handler::confirm_image;
use handlers::create_newsletter::handler::create_newsletter;
use handlers::delete_newsletter::handler::delete_newsletter;
use handlers::get_newsletter::handler::get_newsletter;
use handlers::list_newsletters::handler::list_newsletters;
use handlers::publish_newsletter::handler::publish_newsletter;
use handlers::remove_image::handler::remove_image;
use handlers::restore_newsletter::handler::restore_newsletter;
use handlers::start_image_upload::handler::start_image_upload;
use handlers::unpublish_newsletter::handler::unpublish_newsletter;
use handlers::update_newsletter::handler::update_newsletter;

/// The Newsletter management routes, added to `scope`. The admin and the Publisher scopes both
/// mount them, so the two can never offer different operations: the service decides, from the
/// caller, which Newsletters they may manage and what they may do to them.
pub(crate) fn newsletter_routes<N: NewsletterServicePort>(scope: Scope) -> Scope {
    scope
        .route("", get().to(list_newsletters::<N>))
        .route("", post().to(create_newsletter::<N>))
        .route("/{id}", get().to(get_newsletter::<N>))
        .route("/{id}", patch().to(update_newsletter::<N>))
        .route("/{id}", delete().to(delete_newsletter::<N>))
        .route("/{id}/publish", post().to(publish_newsletter::<N>))
        .route("/{id}/unpublish", post().to(unpublish_newsletter::<N>))
        .route("/{id}/restore", post().to(restore_newsletter::<N>))
        .route(
            "/{id}/images/{kind}/uploads",
            post().to(start_image_upload::<N>),
        )
        .route("/{id}/images/{kind}", post().to(confirm_image::<N>))
        .route("/{id}/images/{kind}", delete().to(remove_image::<N>))
}
