use crate::domain::access::entities::publisher_profile::PublisherProfile;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// A Publisher's own Publisher Profile, as they see it. Optional fields that are not set are
/// `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileResponseDto {
    display_name: String,
    legal_name: Option<String>,
    organisation: Option<String>,
    website: Option<String>,
    description: Option<String>,
    country: Option<String>,
    postal_address: Option<String>,
    /// `not_submitted`, `awaiting_review`, `verified`, `rejected`, `awaiting_re_review` or
    /// `suspended`.
    review_status: &'static str,
    review_requested_at: Option<DateTime<Utc>>,
}

fn text<T: AsRef<str>>(value: &Option<T>) -> Option<String> {
    value.as_ref().map(|v| v.as_ref().to_string())
}

impl From<&PublisherProfile> for ProfileResponseDto {
    fn from(profile: &PublisherProfile) -> Self {
        Self {
            display_name: profile.display_name.as_ref().to_string(),
            legal_name: text(&profile.legal_name),
            organisation: text(&profile.organisation),
            website: text(&profile.website),
            description: text(&profile.description),
            country: text(&profile.country),
            postal_address: text(&profile.postal_address),
            review_status: profile.review_status.as_str(),
            review_requested_at: profile.review_requested_at,
        }
    }
}
