use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::values::{
    Country, DisplayName, LegalName, Organisation, PostalAddress, PublisherDescription,
    ReviewStatus, Website,
};
use crate::domain::shared::ids::AccountId;
use anyhow::Context;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A `publisher_profiles` row.
pub struct ProfileRow {
    pub account_id: Uuid,
    pub display_name: String,
    pub legal_name: Option<String>,
    pub organisation: Option<String>,
    pub website: Option<String>,
    pub description: Option<String>,
    pub country: Option<String>,
    pub review_status: String,
    pub status_before_suspend: Option<String>,
    pub re_review_pending: bool,
    pub review_requested_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub postal_address: Option<String>,
}

impl TryFrom<ProfileRow> for PublisherProfile {
    type Error = anyhow::Error;

    fn try_from(row: ProfileRow) -> Result<Self, Self::Error> {
        let context = || {
            format!(
                "the profile of account {} is stored with invalid data",
                row.account_id
            )
        };
        Ok(PublisherProfile {
            account_id: AccountId::from(row.account_id),
            display_name: DisplayName::new(&row.display_name).with_context(context)?,
            legal_name: row
                .legal_name
                .as_deref()
                .map(LegalName::new)
                .transpose()
                .with_context(context)?,
            organisation: row
                .organisation
                .as_deref()
                .map(Organisation::new)
                .transpose()
                .with_context(context)?,
            website: row
                .website
                .as_deref()
                .map(Website::new)
                .transpose()
                .with_context(context)?,
            description: row
                .description
                .as_deref()
                .map(PublisherDescription::new)
                .transpose()
                .with_context(context)?,
            country: row
                .country
                .as_deref()
                .map(Country::new)
                .transpose()
                .with_context(context)?,
            postal_address: row
                .postal_address
                .as_deref()
                .map(PostalAddress::new)
                .transpose()
                .with_context(context)?,
            review_status: ReviewStatus::try_from(row.review_status.as_str())
                .with_context(context)?,
            status_before_suspend: row
                .status_before_suspend
                .as_deref()
                .map(ReviewStatus::try_from)
                .transpose()
                .with_context(context)?,
            re_review_pending: row.re_review_pending,
            review_requested_at: row.review_requested_at,
            version: profile_version(row.version).with_context(context)?,
        })
    }
}

/// A Profile's version as read from storage.
pub fn profile_version(stored: i64) -> Result<u64, anyhow::Error> {
    u64::try_from(stored).with_context(|| format!("profile version {stored} is negative"))
}

/// A Profile's version as stored. The column is a `bigint` with a check that it is not
/// negative.
pub fn stored_version(version: u64) -> Result<i64, anyhow::Error> {
    i64::try_from(version).with_context(|| format!("profile version {version} is too large"))
}
