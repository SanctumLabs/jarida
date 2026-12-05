use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
use crate::domain::newsletter::values::description::Description;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::slug::Slug;
use crate::domain::shared::ids::{AccountId, NewsletterId};
use anyhow::{Context, anyhow};
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A `newsletters` row with its current images.
pub struct NewsletterRow {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub created_by: Uuid,
    pub owner_id: Uuid,
    pub status: String,
    pub status_before_delete: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<Uuid>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<Uuid>,
    pub icon: Option<String>,
    pub banner: Option<String>,
}

impl TryFrom<NewsletterRow> for Newsletter {
    type Error = anyhow::Error;

    fn try_from(row: NewsletterRow) -> Result<Self, Self::Error> {
        let context = || format!("newsletter {} is stored with invalid data", row.id);
        let status = NewsletterStatus::try_from(row.status.as_str()).with_context(context)?;
        let published = stamp(row.published_at, row.published_by).with_context(context)?;
        let status_before_delete = row
            .status_before_delete
            .as_deref()
            .map(NewsletterStatus::try_from)
            .transpose()
            .with_context(context)?;
        Ok(Newsletter::restore_from_storage(
            NewsletterId::from(row.id),
            NewsletterName::new(&row.name).with_context(context)?,
            Slug::new(&row.slug).with_context(context)?,
            Description::new(&row.description).with_context(context)?,
            AccountId::from(row.created_by),
            AccountId::from(row.owner_id),
            status,
            status_before_delete,
            published,
            stamp(row.deleted_at, row.deleted_by).with_context(context)?,
            row.icon
                .map(ObjectKey::new)
                .transpose()
                .with_context(context)?,
            row.banner
                .map(ObjectKey::new)
                .transpose()
                .with_context(context)?,
        ))
    }
}

/// A Newsletter whose name or Slug a claim may collide with, locked.
pub struct Holder {
    pub id: Uuid,
    pub name_key: String,
    pub slug: String,
    pub status: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

impl Holder {
    /// Whether this is a Deleted Newsletter whose Restore Window has passed.
    pub fn is_purgeable(&self, purgeable_before: DateTime<Utc>) -> bool {
        self.status == NewsletterStatus::Deleted.as_str()
            && self
                .deleted_at
                .is_some_and(|deleted_at| deleted_at < purgeable_before)
    }
}

/// A stamp is a time and an Account, or neither: the database checks it.
pub(crate) fn stamp(at: Option<DateTime<Utc>>, by: Option<Uuid>) -> anyhow::Result<Option<Stamp>> {
    match (at, by) {
        (Some(at), Some(by)) => Ok(Some(Stamp {
            at,
            by: AccountId::from(by),
        })),
        (None, None) => Ok(None),
        _ => Err(anyhow!("a stamp has only one of its time and its Account")),
    }
}
