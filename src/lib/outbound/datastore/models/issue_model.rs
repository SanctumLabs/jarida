use crate::domain::access::values::PostalAddress;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::{Cancellation, Issue};
use crate::domain::newsletter::entities::newsletter::Stamp;
use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::issue_subject::IssueSubject;
use crate::domain::newsletter::values::issue_version::IssueVersion;
use crate::domain::newsletter::values::rendition::Rendition;
use crate::domain::shared::ids::AccountId;
use crate::outbound::datastore::models::newsletter_model::stamp;
use anyhow::{Context, anyhow};
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// An `issues` row.
pub struct IssueRow {
    pub id: Uuid,
    pub newsletter_id: Uuid,
    pub subject: String,
    pub body: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub created_by: Uuid,
    pub sent_at: Option<DateTime<Utc>>,
    pub sent_by: Option<Uuid>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<Uuid>,
    pub rendered_html: Option<String>,
    pub rendered_text: Option<String>,
    pub postal_address: Option<String>,
    pub version: i64,
    pub audience_count: i64,
}

impl TryFrom<IssueRow> for Issue {
    type Error = anyhow::Error;

    fn try_from(row: IssueRow) -> Result<Self, Self::Error> {
        let context = || format!("issue {} is stored with invalid data", row.id);
        let rendition = match (row.rendered_html, row.rendered_text) {
            (Some(html), Some(text)) => Some(Rendition::new(html, text).with_context(context)?),
            (None, None) => None,
            _ => {
                return Err(anyhow!("a rendition has only one of its HTML and its text"))
                    .with_context(context);
            }
        };
        Ok(Issue::restore_from_storage(
            IssueId::from(row.id),
            NewsletterId::from(row.newsletter_id),
            IssueSubject::new(&row.subject).with_context(context)?,
            IssueBody::new(&row.body).with_context(context)?,
            IssueStatus::try_from(row.status.as_str()).with_context(context)?,
            Stamp {
                at: row.created_at,
                by: AccountId::from(row.created_by),
            },
            stamp(row.sent_at, row.sent_by).with_context(context)?,
            match (row.cancelled_at, row.cancelled_by) {
                (Some(at), by) => Some(Cancellation {
                    at,
                    by: by.map(AccountId::from),
                }),
                (None, None) => None,
                (None, Some(_)) => {
                    return Err(anyhow!("cancelled_by is set without cancelled_at"))
                        .with_context(context);
                }
            },
            rendition,
            row.postal_address
                .as_deref()
                .map(PostalAddress::new)
                .transpose()
                .with_context(context)?,
            u64::try_from(row.audience_count).with_context(context)?,
            u64::try_from(row.version)
                .ok()
                .and_then(|v| IssueVersion::new(v).ok())
                .ok_or_else(|| anyhow!("version {} is not a version", row.version))
                .with_context(context)?,
        ))
    }
}
