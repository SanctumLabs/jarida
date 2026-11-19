use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// A Newsletter as an Admin sees it, in any status.
///
/// A Deleted Newsletter whose Restore Window has passed stays in the admin list and get until it
/// is purged, so this says so: `status` is still `deleted`, `restorable_until` is in the past and
/// `permanently_deleted` is `true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdminNewsletterResponseDto {
    id: String,
    name: String,
    slug: String,
    description: String,
    status: &'static str,
    icon_url: Option<String>,
    banner_url: Option<String>,
    created_by: String,
    published_at: Option<DateTime<Utc>>,
    published_by: Option<String>,
    deleted_at: Option<DateTime<Utc>>,
    deleted_by: Option<String>,
    restorable_until: Option<DateTime<Utc>>,
    permanently_deleted: bool,
}

impl AdminNewsletterResponseDto {
    /// `now` decides whether a Deleted Newsletter is Permanently Deleted.
    pub fn new<N: NewsletterServicePort>(
        newsletter: &Newsletter,
        service: &N,
        now: DateTime<Utc>,
    ) -> Self {
        let window = service.restore_window();
        let by = |stamp: Option<&Stamp>| stamp.map(|s| s.by.as_uuid().to_string());
        let at = |stamp: Option<&Stamp>| stamp.map(|s| s.at);
        Self {
            id: newsletter.id().as_uuid().to_string(),
            name: newsletter.name().to_string(),
            slug: newsletter.slug().to_string(),
            description: newsletter.description().as_ref().to_string(),
            status: newsletter.status().as_str(),
            icon_url: newsletter.icon().map(|key| service.image_url(key)),
            banner_url: newsletter.banner().map(|key| service.image_url(key)),
            created_by: newsletter.created_by().as_uuid().to_string(),
            published_at: at(newsletter.published()),
            published_by: by(newsletter.published()),
            deleted_at: at(newsletter.deleted()),
            deleted_by: by(newsletter.deleted()),
            restorable_until: newsletter.restorable_until(window),
            permanently_deleted: newsletter.is_permanently_deleted(now, window),
        }
    }
}
