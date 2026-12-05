use crate::domain::access::ports::dto::publisher::PublisherDetail;
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// One Publisher as an Admin reviews them: the whole Profile, the legal name included, the
/// Account's email and creation time, and the Publisher's Newsletters in any status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublisherDetailResponseDto {
    id: String,
    email: String,
    created_at: DateTime<Utc>,
    display_name: String,
    legal_name: Option<String>,
    organisation: Option<String>,
    website: Option<String>,
    description: Option<String>,
    country: Option<String>,
    postal_address: Option<String>,
    review_status: &'static str,
    /// Set while `suspended`: where reinstating returns to.
    status_before_suspend: Option<&'static str>,
    /// Set while `suspended` when the legal name or organisation changed: reinstating then
    /// awaits re-review.
    re_review_pending: bool,
    review_requested_at: Option<DateTime<Utc>>,
    /// The Profile's version: the Viewed Version a verify or reject sends back as
    /// `expected_version`, so the Admin decides only on what they were shown.
    version: u64,
    newsletters: Vec<NewsletterResponseDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct NewsletterResponseDto {
    id: String,
    name: String,
    status: &'static str,
}

impl From<&NewsletterSummary> for NewsletterResponseDto {
    fn from(newsletter: &NewsletterSummary) -> Self {
        Self {
            id: newsletter.id.as_uuid().to_string(),
            name: newsletter.name.as_ref().to_string(),
            status: newsletter.status.as_str(),
        }
    }
}

fn text<T: AsRef<str>>(value: &Option<T>) -> Option<String> {
    value.as_ref().map(|v| v.as_ref().to_string())
}

impl From<&PublisherDetail> for PublisherDetailResponseDto {
    fn from(detail: &PublisherDetail) -> Self {
        let profile = &detail.profile;
        Self {
            id: profile.account_id.as_uuid().to_string(),
            email: detail.email.as_ref().to_string(),
            created_at: detail.created_at,
            display_name: profile.display_name.as_ref().to_string(),
            legal_name: text(&profile.legal_name),
            organisation: text(&profile.organisation),
            website: text(&profile.website),
            description: text(&profile.description),
            country: text(&profile.country),
            postal_address: text(&profile.postal_address),
            review_status: profile.review_status.as_str(),
            status_before_suspend: profile.status_before_suspend.map(|s| s.as_str()),
            re_review_pending: profile.re_review_pending,
            review_requested_at: profile.review_requested_at,
            version: profile.version,
            // A purged Newsletter is gone as far as an Admin is concerned.
            newsletters: detail
                .newsletters
                .iter()
                .filter(|n| !n.purged)
                .map(NewsletterResponseDto::from)
                .collect(),
        }
    }
}
