use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use serde::Serialize;

/// A Published Newsletter as the public sees it. An Icon or Banner the Newsletter has not got is
/// `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewsletterResponseDto {
    id: String,
    name: String,
    slug: String,
    description: String,
    icon_url: Option<String>,
    banner_url: Option<String>,
}

impl NewsletterResponseDto {
    /// `service` makes the image URLs, so the public address of an image is known in one place.
    pub fn new<N: NewsletterServicePort>(newsletter: &Newsletter, service: &N) -> Self {
        Self {
            id: newsletter.id().as_uuid().to_string(),
            name: newsletter.name().to_string(),
            slug: newsletter.slug().to_string(),
            description: newsletter.description().as_ref().to_string(),
            icon_url: newsletter.icon().map(|key| service.image_url(key)),
            banner_url: newsletter.banner().map(|key| service.image_url(key)),
        }
    }
}
