use std::sync::Arc;
use crate::domain::newsletter::service::NewsletterServicePort;

#[derive(Debug)]
/// The global application state shared between all request handlers.
struct AppState<BS: NewsletterServicePort> {
    newsletter_service: Arc<BS>,
}
