use crate::domain::access::entities::publisher_profile::PublisherProfile;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// A Publisher as the review list and the review actions show them. It leaves out the legal
/// name, which only [`PublisherDetailResponseDto`] shows.
///
/// [`PublisherDetailResponseDto`]:
///     crate::inbound::http::admin::publishers::handlers::dto::publisher_detail_response_dto::PublisherDetailResponseDto
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublisherResponseDto {
    id: String,
    display_name: String,
    organisation: Option<String>,
    /// `not_submitted`, `awaiting_review`, `verified`, `rejected`, `awaiting_re_review` or
    /// `suspended`.
    review_status: &'static str,
    review_requested_at: Option<DateTime<Utc>>,
}

impl From<&PublisherProfile> for PublisherResponseDto {
    fn from(profile: &PublisherProfile) -> Self {
        Self {
            id: profile.account_id.as_uuid().to_string(),
            display_name: profile.display_name.as_ref().to_string(),
            organisation: profile
                .organisation
                .as_ref()
                .map(|o| o.as_ref().to_string()),
            review_status: profile.review_status.as_str(),
            review_requested_at: profile.review_requested_at,
        }
    }
}
