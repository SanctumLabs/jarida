use crate::domain::access::ports::dto::authenticated_account::PublisherStanding;
use crate::domain::access::values::ReviewStatus;
use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::ports::newsletter_datastore::{
    ConfirmImageStoreError, NewsletterDatastorePort, SaveNewsletterError,
    StartImageUploadStoreError, UpdateNewsletterStoreError,
};
use crate::domain::newsletter::ports::newsletter_purge::{NewsletterPurgePort, PurgeStep};
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::slug::Slug;
use crate::domain::shared::ids::AccountId;
use crate::infra::database::postgres_client::PostgresClient;
use crate::infra::database::utils;
use crate::outbound::datastore::audit;
use crate::outbound::datastore::models::newsletter_model::{Holder, NewsletterRow};
use anyhow::{Context, anyhow};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use std::num::{NonZeroU32, NonZeroUsize};
use uuid::Uuid;

/// The unique index on `newsletters.name_key` over Newsletters that are not purged.
const NAME_KEY_INDEX: &str = "newsletters_name_key_idx";
/// The unique index on `newsletters.slug` over Newsletters that are not purged.
const SLUG_INDEX: &str = "newsletters_slug_idx";

/// How often an insert starts over after another insert took its Slug between the lookup and the
/// write.
const SLUG_ATTEMPTS: usize = 5;

/// A PostgreSQL-backed implementation of the [`NewsletterDatastorePort`] trait.
///
/// A [`Newsletter`] is stored in `newsletters`, and its Icon and Banner in `newsletter_images`:
/// the entity's keys are the `current` image of each kind. Uniqueness of the Newsletter Name is
/// decided on `name_key`, the domain's own case folding (`NewsletterName::key`), never on
/// Postgres's `lower()`, which can fold non-ASCII text differently.
///
/// Every write runs in one transaction that first records its [`AuditEvent`] ([`audit::record`],
/// which also tags the transaction with the Actor for the Change Record triggers), then makes
/// the change.
///
/// Locks are taken in one order: a Publisher's write first locks their `publisher_profiles` row
/// `FOR SHARE` (an unreviewed Publisher's create `FOR NO KEY UPDATE`, so their capped creates
/// count one at a time), as the access datastore's suspension and removal lock it `FOR UPDATE`
/// before the Publisher's Newsletters; then `newsletters` rows, `FOR NO KEY UPDATE` (it excludes every other
/// writer of the row, but not the `FOR KEY SHARE` lock that inserting a row that references it
/// takes) and all in one statement ordered by id, then `newsletter_images` rows. A claim of a
/// name or Slug locks every Newsletter that could collide first, so it sees those rows' current
/// status, purges the Permanently Deleted ones among them, and cannot race another claim for them.
#[derive(Debug, Clone)]
pub struct NewsletterDatastore {
    /// Reference to the database client used to communicate with the PostgreSQL database.
    client: PostgresClient,
}

/// How a write locks the Owner's Publisher Profile.
#[derive(Debug, Clone, Copy)]
enum ProfileLock {
    /// `FOR SHARE`: waits for a suspension or removal, and lets other writes by the Owner run.
    Shared,
    /// `FOR NO KEY UPDATE`: also excludes every other exclusive lock, so capped creates by the
    /// Owner run one at a time. The foreign keys' `FOR KEY SHARE` is not blocked.
    Exclusive,
}

/// Why one attempt to insert a Newsletter did not store it.
enum InsertFailure {
    NameTaken,
    /// The Owner's Publisher standing changed.
    StandingChanged,
    /// The Owner owns as many Newsletters as they may.
    LimitReached,
    /// Another insert took the Slug after this one chose it.
    SlugTaken,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for InsertFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl NewsletterDatastore {
    /// Creates a new instance of [`NewsletterDatastore`].
    ///
    /// # Arguments
    /// * `client` - A configured [`PostgresClient`] instance.
    pub fn new(client: PostgresClient) -> Self {
        Self { client }
    }

    /// Locks the Newsletter's row until `tx` ends and reads its stored status, if it is stored
    /// and not purged.
    #[tracing::instrument(
        name = "Lock a newsletter row in the database",
        skip_all,
        fields(newsletter_id = %id.as_uuid())
    )]
    async fn lock_newsletter(
        tx: &mut Transaction<'_, Postgres>,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterStatus>, anyhow::Error> {
        let status = sqlx::query_scalar!(
            r#"SELECT status FROM newsletters WHERE id = $1 AND status <> 'purged' FOR NO KEY UPDATE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("failed to lock newsletter {}", id.as_uuid()))?;

        status
            .map(|status| {
                NewsletterStatus::try_from(status.as_str()).with_context(|| {
                    format!("newsletter {} is stored with invalid data", id.as_uuid())
                })
            })
            .transpose()
    }

    /// Frees the name and Slug of a Permanently Deleted Newsletter by setting its status to
    /// `purged`, recording a `newsletter.purged` Audit Event by `actor` at `occurred_at` first. Its
    /// Pending and Confirmed Subscriptions close in the same transaction, at most `limit` of them
    /// if one is given, and the event counts them as `closed_subscriptions`. Returns that count.
    /// The caller holds the Newsletter's row lock.
    #[tracing::instrument(
        name = "Purge a newsletter in the database",
        skip_all,
        fields(newsletter_id = %id)
    )]
    async fn purge(
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        actor: &Actor,
        occurred_at: DateTime<Utc>,
        limit: Option<NonZeroU32>,
    ) -> Result<u64, anyhow::Error> {
        let live = Self::lock_live_subscriptions(tx, id, limit).await?;
        let event = AuditEvent::at(
            occurred_at,
            actor.clone(),
            AuditAction::NewsletterPurged,
            Resource::newsletter(&NewsletterId::from(id)),
        )
        .with_detail("closed_subscriptions", live.len().to_string());
        audit::record(tx, &event).await?;
        let closed = Self::close_subscriptions(tx, id, &live).await?;

        sqlx::query!(
            r#"UPDATE newsletters SET status = 'purged', updated_at = now() WHERE id = $1"#,
            id,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to purge newsletter {id}"))?;
        Ok(closed)
    }

    /// Locks the Pending and Confirmed Subscriptions of Newsletter `id`, at most `limit` of them if
    /// one is given, and returns their ids. The caller holds the Newsletter's row lock, and every
    /// write to its Subscriptions takes that lock first, so none of them can end, confirm or
    /// appear until the transaction ends.
    async fn lock_live_subscriptions(
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        limit: Option<NonZeroU32>,
    ) -> Result<Vec<Uuid>, anyhow::Error> {
        sqlx::query_scalar!(
            r#"SELECT id FROM subscriptions
            WHERE newsletter_id = $1 AND status IN ('pending', 'confirmed')
            ORDER BY id
            LIMIT $2
            FOR UPDATE"#,
            id,
            limit.map(|limit| i64::from(limit.get())),
        )
        .fetch_all(&mut **tx)
        .await
        .with_context(|| format!("failed to lock the subscriptions of newsletter {id}"))
    }

    /// Closes the Subscriptions `live` of Newsletter `id`, which the caller locked and recorded an
    /// Audit Event for, and returns how many there were.
    async fn close_subscriptions(
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        live: &[Uuid],
    ) -> Result<u64, anyhow::Error> {
        let closed = sqlx::query!(
            r#"UPDATE subscriptions SET status = 'closed', ended_at = now(), updated_at = now()
            WHERE id = ANY($1) AND status IN ('pending', 'confirmed')"#,
            live,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to close the subscriptions of newsletter {id}"))?
        .rows_affected();
        anyhow::ensure!(
            closed == live.len() as u64,
            "closed {closed} subscriptions of newsletter {id}, but recorded {}",
            live.len()
        );
        Ok(closed)
    }

    /// Locks the Publisher Profile of `owner` `FOR SHARE`, so that a suspension or a removal of
    /// the owner (which lock it `FOR UPDATE` before the owner's Newsletters) waits for this
    /// transaction, and reads its Review Status. `None` if the owner has no Profile, or their
    /// Account is no longer Active. The caller takes it before any Newsletter row.
    #[tracing::instrument(
        name = "Lock the publisher profile of a newsletter owner in the database",
        skip_all,
        fields(account_id = %owner.as_uuid())
    )]
    pub(crate) async fn publisher_standing_for_update(
        tx: &mut Transaction<'_, Postgres>,
        owner: &AccountId,
    ) -> Result<Option<ReviewStatus>, anyhow::Error> {
        Self::publisher_standing_locked(tx, owner, ProfileLock::Shared).await
    }

    /// [`Self::publisher_standing_for_update`], locking the Profile as `lock` says.
    async fn publisher_standing_locked(
        tx: &mut Transaction<'_, Postgres>,
        owner: &AccountId,
        lock: ProfileLock,
    ) -> Result<Option<ReviewStatus>, anyhow::Error> {
        let context = || format!("failed to lock the profile of account {}", owner.as_uuid());
        let status = match lock {
            ProfileLock::Shared => sqlx::query_scalar!(
                r#"SELECT review_status FROM publisher_profiles WHERE account_id = $1 FOR SHARE"#,
                owner.as_uuid(),
            )
            .fetch_optional(&mut **tx)
            .await
            .with_context(context)?,
            ProfileLock::Exclusive => sqlx::query_scalar!(
                r#"SELECT review_status FROM publisher_profiles WHERE account_id = $1
                FOR NO KEY UPDATE"#,
                owner.as_uuid(),
            )
            .fetch_optional(&mut **tx)
            .await
            .with_context(context)?,
        };
        let Some(status) = status else {
            return Ok(None);
        };

        // A removal does not change the Profile, only locks it, so the lock above returns the
        // row as it was. Its own statement, run after the lock is held, sees a removal that
        // committed while this waited.
        let active = sqlx::query_scalar!(
            r#"SELECT status = 'active' AS "active!" FROM accounts WHERE id = $1"#,
            owner.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(context)?;
        if active != Some(true) {
            return Ok(None);
        }

        ReviewStatus::try_from(status.as_str())
            .map(Some)
            .with_context(|| {
                format!(
                    "the profile of account {} is stored with invalid data",
                    owner.as_uuid()
                )
            })
    }

    /// Whether the Owner of `newsletter` still has `expected_standing`, read through
    /// [`Self::publisher_standing_for_update`], whose lock lasts until `tx` ends. `true` when no
    /// standing is expected. The caller takes it before any Newsletter row.
    async fn standing_holds(
        tx: &mut Transaction<'_, Postgres>,
        newsletter: &Newsletter,
        expected_standing: Option<&PublisherStanding>,
    ) -> Result<bool, anyhow::Error> {
        let Some(expected) = expected_standing else {
            return Ok(true);
        };
        let stored = Self::publisher_standing_for_update(tx, newsletter.owner_id()).await?;
        Ok(stored == Some(expected.review_status))
    }

    /// One attempt to store `newsletter` under the first free Slug.
    async fn try_insert(
        &self,
        newsletter: &Newsletter,
        purgeable_before: DateTime<Utc>,
        expected_standing: Option<&PublisherStanding>,
        max_owned: Option<NonZeroUsize>,
        event: &AuditEvent,
    ) -> Result<Slug, InsertFailure> {
        let mut tx = self.client.begin_transaction().await?;
        let name_key = newsletter.name().key();
        let base = newsletter.slug();

        // The Owner's Profile is locked before any Newsletter row. A capped create locks it so
        // that it excludes every other capped create by the Owner, so the count below is the
        // count when this commits.
        if let Some(expected) = expected_standing {
            let owner = newsletter.owner_id();
            let stored = if max_owned.is_some() {
                Self::publisher_standing_locked(&mut tx, owner, ProfileLock::Exclusive).await?
            } else {
                Self::publisher_standing_locked(&mut tx, owner, ProfileLock::Shared).await?
            };
            if stored != Some(expected.review_status) {
                return Err(InsertFailure::StandingChanged);
            }
            if let Some(max) = max_owned {
                let owned = sqlx::query_scalar!(
                    r#"SELECT count(*) AS "owned!" FROM newsletters
                    WHERE owner_id = $1 AND status <> 'purged'
                      AND NOT (status = 'deleted' AND deleted_at < $2)"#,
                    owner.as_uuid(),
                    purgeable_before,
                )
                .fetch_one(&mut *tx)
                .await
                .with_context(|| {
                    format!("failed to count the newsletters of {}", owner.as_uuid())
                })?;
                if usize::try_from(owned).unwrap_or(usize::MAX) >= max.get() {
                    return Err(InsertFailure::LimitReached);
                }
            }
        }

        // Every Newsletter that holds the name or could hold a Slug in the series, locked in one
        // statement in id order.
        let mut holders = sqlx::query_as!(
            Holder,
            r#"SELECT id, name_key, slug, status, deleted_at FROM newsletters
            WHERE status <> 'purged'
              AND (name_key = $1 OR slug = $2 OR slug ~ ('^' || $2 || '-[0-9]+$'))
            ORDER BY id
            FOR NO KEY UPDATE"#,
            name_key,
            base.as_ref(),
        )
        .fetch_all(&mut *tx)
        .await
        .context("failed to lock the newsletters that could collide")?;

        if holders
            .iter()
            .any(|h| h.name_key == name_key && !h.is_purgeable(purgeable_before))
        {
            return Err(InsertFailure::NameTaken);
        }
        for holder in holders.iter().filter(|h| h.name_key == name_key) {
            Self::purge(&mut tx, holder.id, event.actor(), event.occurred_at(), None).await?;
        }
        holders.retain(|h| h.name_key != name_key);

        let mut slug = base.clone();
        let mut n = 1;
        loop {
            let (purgeable, held): (Vec<_>, Vec<_>) = holders
                .iter()
                .filter(|h| h.slug == slug.as_ref())
                .partition(|h| h.is_purgeable(purgeable_before));
            for holder in &purgeable {
                Self::purge(&mut tx, holder.id, event.actor(), event.occurred_at(), None).await?;
            }
            if held.is_empty() {
                break;
            }
            n += 1;
            slug = base.with_suffix(n);
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"INSERT INTO newsletters
                (id, name, name_key, slug, description, created_by, owner_id, status,
                 status_before_delete, published_at, published_by, deleted_at, deleted_by)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)"#,
            newsletter.id().as_uuid(),
            newsletter.name().as_ref(),
            name_key,
            slug.as_ref(),
            newsletter.description().as_ref(),
            newsletter.created_by().as_uuid(),
            newsletter.owner_id().as_uuid(),
            newsletter.status().as_str(),
            newsletter.status_before_delete().map(|s| s.as_str()),
            newsletter.published().map(|s| s.at),
            newsletter.published().map(|s| s.by.as_uuid()),
            newsletter.deleted().map(|s| s.at),
            newsletter.deleted().map(|s| s.by.as_uuid()),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if utils::is_unique_violation_of(&e, NAME_KEY_INDEX) {
                InsertFailure::NameTaken
            } else if utils::is_unique_violation_of(&e, SLUG_INDEX) {
                InsertFailure::SlugTaken
            } else {
                InsertFailure::Failed(anyhow!(e).context(format!(
                    "failed to insert newsletter {}",
                    newsletter.id().as_uuid()
                )))
            }
        })?;

        tx.commit()
            .await
            .context("failed to commit the newsletter")?;
        Ok(slug)
    }

    /// Rebuilds Newsletters from rows, through `Newsletter::restore_from_storage` only.
    fn into_newsletters(rows: Vec<NewsletterRow>) -> Result<Vec<Newsletter>, anyhow::Error> {
        rows.into_iter().map(Newsletter::try_from).collect()
    }
}

impl NewsletterDatastorePort for NewsletterDatastore {
    #[tracing::instrument(
        name = "Insert a newsletter in the database",
        skip_all,
        fields(newsletter_id = %newsletter.id().as_uuid())
    )]
    async fn insert(
        &self,
        newsletter: &Newsletter,
        purgeable_before: DateTime<Utc>,
        expected_standing: Option<&PublisherStanding>,
        max_owned: Option<NonZeroUsize>,
        event: &AuditEvent,
    ) -> Result<Slug, SaveNewsletterError> {
        for _ in 0..SLUG_ATTEMPTS {
            match self
                .try_insert(
                    newsletter,
                    purgeable_before,
                    expected_standing,
                    max_owned,
                    event,
                )
                .await
            {
                Ok(slug) => return Ok(slug),
                Err(InsertFailure::NameTaken) => {
                    tracing::debug!("a newsletter with the name already exists");
                    return Err(SaveNewsletterError::NameTaken);
                }
                Err(InsertFailure::StandingChanged) => {
                    tracing::debug!("the publisher's standing changed while creating");
                    return Err(SaveNewsletterError::StandingChanged);
                }
                Err(InsertFailure::LimitReached) => {
                    tracing::debug!("the owner owns as many newsletters as they may");
                    return Err(SaveNewsletterError::LimitReached);
                }
                Err(InsertFailure::SlugTaken) => {
                    tracing::debug!("another newsletter took the slug first, trying again");
                }
                Err(InsertFailure::Failed(e)) => return Err(e.into()),
            }
        }
        Err(anyhow!(
            "could not find a free slug for newsletter {} in {SLUG_ATTEMPTS} attempts",
            newsletter.id().as_uuid()
        )
        .into())
    }

    #[tracing::instrument(
        name = "Update a newsletter in the database",
        skip_all,
        fields(newsletter_id = %newsletter.id().as_uuid())
    )]
    async fn update(
        &self,
        newsletter: &Newsletter,
        read_status: NewsletterStatus,
        expected_standing: Option<&PublisherStanding>,
        purgeable_before: DateTime<Utc>,
        event: &AuditEvent,
    ) -> Result<(), UpdateNewsletterStoreError> {
        let mut tx = self.client.begin_transaction().await?;
        let name_key = newsletter.name().key();

        // The Owner's Profile is locked before any Newsletter row.
        if !Self::standing_holds(&mut tx, newsletter, expected_standing).await? {
            return Err(UpdateNewsletterStoreError::StandingChanged);
        }

        // The Newsletter and every other one that holds the name, locked in one statement in id
        // order.
        let holders = sqlx::query_as!(
            Holder,
            r#"SELECT id, name_key, slug, status, deleted_at FROM newsletters
            WHERE id = $1 OR (status <> 'purged' AND name_key = $2)
            ORDER BY id
            FOR NO KEY UPDATE"#,
            newsletter.id().as_uuid(),
            name_key,
        )
        .fetch_all(&mut *tx)
        .await
        .context("failed to lock the newsletters that could collide")?;

        let stored_status = holders
            .iter()
            .find(|h| h.id == newsletter.id().as_uuid())
            .map(|h| h.status.as_str());
        if stored_status != Some(read_status.as_str()) {
            return Err(UpdateNewsletterStoreError::StatusChanged);
        }

        let others: Vec<&Holder> = holders
            .iter()
            .filter(|h| h.id != newsletter.id().as_uuid())
            .collect();
        if others.iter().any(|h| !h.is_purgeable(purgeable_before)) {
            return Err(UpdateNewsletterStoreError::NameTaken);
        }
        for holder in &others {
            Self::purge(&mut tx, holder.id, event.actor(), event.occurred_at(), None).await?;
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"UPDATE newsletters SET
                name = $2, name_key = $3, description = $4, owner_id = $5, status = $6,
                status_before_delete = $7, published_at = $8, published_by = $9,
                deleted_at = $10, deleted_by = $11, updated_at = now()
            WHERE id = $1"#,
            newsletter.id().as_uuid(),
            newsletter.name().as_ref(),
            name_key,
            newsletter.description().as_ref(),
            newsletter.owner_id().as_uuid(),
            newsletter.status().as_str(),
            newsletter.status_before_delete().map(|s| s.as_str()),
            newsletter.published().map(|s| s.at),
            newsletter.published().map(|s| s.by.as_uuid()),
            newsletter.deleted().map(|s| s.at),
            newsletter.deleted().map(|s| s.by.as_uuid()),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if utils::is_unique_violation_of(&e, NAME_KEY_INDEX) {
                UpdateNewsletterStoreError::NameTaken
            } else {
                anyhow!(e)
                    .context(format!(
                        "failed to update newsletter {}",
                        newsletter.id().as_uuid()
                    ))
                    .into()
            }
        })?;

        tx.commit()
            .await
            .context("failed to commit the newsletter")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Find a newsletter in the database",
        skip_all,
        fields(newsletter_id = %id.as_uuid())
    )]
    async fn find(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
        sqlx::query_as!(
            NewsletterRow,
            r#"SELECT n.id, n.name, n.slug, n.description, n.created_by, n.owner_id, n.status,
                n.status_before_delete, n.published_at, n.published_by, n.deleted_at, n.deleted_by,
                icon.object_key AS "icon?", banner.object_key AS "banner?"
            FROM newsletters n
            LEFT JOIN newsletter_images icon
                ON icon.newsletter_id = n.id AND icon.kind = 'icon' AND icon.status = 'current'
            LEFT JOIN newsletter_images banner
                ON banner.newsletter_id = n.id AND banner.kind = 'banner'
               AND banner.status = 'current'
            WHERE n.id = $1 AND n.status <> 'purged'"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up newsletter {}", id.as_uuid()))?
        .map(Newsletter::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "Find the owner of a purged newsletter in the database",
        skip_all
    )]
    async fn find_purged_owner(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<AccountId>, anyhow::Error> {
        let owner = sqlx::query_scalar!(
            r#"SELECT owner_id FROM newsletters WHERE id = $1 AND status = 'purged'"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up newsletter {}", id.as_uuid()))?;
        Ok(owner.map(AccountId::from))
    }

    #[tracing::instrument(name = "List published newsletters in the database", skip_all)]
    async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
        let rows = sqlx::query_as!(
            NewsletterRow,
            r#"SELECT n.id, n.name, n.slug, n.description, n.created_by, n.owner_id, n.status,
                n.status_before_delete, n.published_at, n.published_by, n.deleted_at, n.deleted_by,
                icon.object_key AS "icon?", banner.object_key AS "banner?"
            FROM newsletters n
            LEFT JOIN newsletter_images icon
                ON icon.newsletter_id = n.id AND icon.kind = 'icon' AND icon.status = 'current'
            LEFT JOIN newsletter_images banner
                ON banner.newsletter_id = n.id AND banner.kind = 'banner'
               AND banner.status = 'current'
            WHERE n.status = 'published'
            ORDER BY n.published_at DESC, n.id DESC
            LIMIT $1 OFFSET $2"#,
            i64::from(page.per_page()),
            i64::try_from(page.offset()).context("the page offset is too large")?,
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to list the published newsletters")?;
        Self::into_newsletters(rows)
    }

    #[tracing::instrument(name = "List newsletters for admins in the database", skip_all)]
    async fn list_for_admins(
        &self,
        owner: Option<&AccountId>,
    ) -> Result<Vec<Newsletter>, anyhow::Error> {
        let rows = sqlx::query_as!(
            NewsletterRow,
            r#"SELECT n.id, n.name, n.slug, n.description, n.created_by, n.owner_id, n.status,
                n.status_before_delete, n.published_at, n.published_by, n.deleted_at, n.deleted_by,
                icon.object_key AS "icon?", banner.object_key AS "banner?"
            FROM newsletters n
            LEFT JOIN newsletter_images icon
                ON icon.newsletter_id = n.id AND icon.kind = 'icon' AND icon.status = 'current'
            LEFT JOIN newsletter_images banner
                ON banner.newsletter_id = n.id AND banner.kind = 'banner'
               AND banner.status = 'current'
            WHERE n.status <> 'purged' AND ($1::uuid IS NULL OR n.owner_id = $1)
            ORDER BY n.created_at DESC, n.id DESC"#,
            owner.map(AccountId::as_uuid),
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to list the newsletters")?;
        Self::into_newsletters(rows)
    }

    #[tracing::instrument(
        name = "Start an image upload in the database",
        skip_all,
        fields(newsletter_id = %newsletter.id().as_uuid(), kind = kind.as_str())
    )]
    async fn start_image_upload(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        key: &ObjectKey,
        expires_at: DateTime<Utc>,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<(), StartImageUploadStoreError> {
        let id = newsletter.id();
        let mut tx = self.client.begin_transaction().await?;
        // The Owner's Profile is locked before the Newsletter row.
        if !Self::standing_holds(&mut tx, newsletter, expected_standing).await? {
            return Err(StartImageUploadStoreError::StandingChanged);
        }
        audit::record(&mut tx, event).await?;

        // The foreign key only takes `FOR KEY SHARE`, which a Delete's `FOR NO KEY UPDATE` does
        // not conflict with. `FOR SHARE` does, so a Delete that has not committed is waited for,
        // and one that has is seen.
        let status = sqlx::query_scalar!(
            r#"SELECT status FROM newsletters WHERE id = $1 FOR SHARE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock newsletter {}", id.as_uuid()))?;
        if !matches!(
            status.as_deref(),
            Some("draft" | "published" | "unpublished")
        ) {
            return Err(StartImageUploadStoreError::Deleted);
        }

        sqlx::query!(
            r#"INSERT INTO newsletter_images
                (id, newsletter_id, kind, object_key, status, expires_at)
            VALUES ($1, $2, $3, $4, 'pending', $5)"#,
            Uuid::new_v4(),
            id.as_uuid(),
            kind.as_str(),
            key.as_ref(),
            expires_at,
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to store the upload for newsletter {}", id.as_uuid()))?;

        tx.commit().await.context("failed to commit the upload")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Confirm an image upload in the database",
        skip_all,
        fields(newsletter_id = %newsletter.id().as_uuid(), kind = kind.as_str())
    )]
    async fn confirm_image(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        key: &ObjectKey,
        size_bytes: u64,
        content_type: ImageContentType,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<Option<ObjectKey>, ConfirmImageStoreError> {
        let size_bytes = i64::try_from(size_bytes).context("the image size is too large")?;
        let id = newsletter.id();
        let mut tx = self.client.begin_transaction().await?;
        // The Owner's Profile is locked before the Newsletter row.
        if !Self::standing_holds(&mut tx, newsletter, expected_standing).await? {
            return Err(ConfirmImageStoreError::StandingChanged);
        }
        audit::record(&mut tx, event).await?;
        let status = Self::lock_newsletter(&mut tx, id).await?;

        let pending = sqlx::query_scalar!(
            r#"SELECT id FROM newsletter_images
            WHERE newsletter_id = $1 AND kind = $2 AND object_key = $3
              AND status = 'pending' AND expires_at > now()
            FOR UPDATE"#,
            id.as_uuid(),
            kind.as_str(),
            key.as_ref(),
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to look up the pending upload")?;
        let Some(pending) = pending else {
            return Err(ConfirmImageStoreError::NotPending);
        };
        if status.is_none_or(|status| status == NewsletterStatus::Deleted) {
            return Err(ConfirmImageStoreError::StatusChanged);
        }

        let replaced = Self::replace_current_image(&mut tx, id, kind).await?;
        sqlx::query!(
            r#"UPDATE newsletter_images
            SET status = 'current', content_type = $2, size_bytes = $3, confirmed_at = now()
            WHERE id = $1"#,
            pending,
            content_type.as_str(),
            size_bytes,
        )
        .execute(&mut *tx)
        .await
        .context("failed to make the upload the current image")?;

        tx.commit().await.context("failed to commit the image")?;
        Ok(replaced)
    }

    #[tracing::instrument(
        name = "Remove an image in the database",
        skip_all,
        fields(newsletter_id = %newsletter.id().as_uuid(), kind = kind.as_str())
    )]
    async fn remove_image(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<Option<ObjectKey>, ConfirmImageStoreError> {
        let id = newsletter.id();
        let mut tx = self.client.begin_transaction().await?;
        // The Owner's Profile is locked before the Newsletter row.
        if !Self::standing_holds(&mut tx, newsletter, expected_standing).await? {
            return Err(ConfirmImageStoreError::StandingChanged);
        }
        audit::record(&mut tx, event).await?;
        let status = Self::lock_newsletter(&mut tx, id).await?;
        if status.is_none_or(|status| status == NewsletterStatus::Deleted) {
            return Err(ConfirmImageStoreError::StatusChanged);
        }

        let removed = Self::replace_current_image(&mut tx, id, kind).await?;

        tx.commit().await.context("failed to commit the removal")?;
        Ok(removed)
    }
}

impl NewsletterDatastore {
    /// Makes the `current` image of `kind` `replaced` and returns its key, if there was one. The
    /// caller holds the Newsletter's row lock.
    async fn replace_current_image(
        tx: &mut Transaction<'_, Postgres>,
        id: &NewsletterId,
        kind: ImageKind,
    ) -> Result<Option<ObjectKey>, anyhow::Error> {
        sqlx::query_scalar!(
            r#"UPDATE newsletter_images SET status = 'replaced'
            WHERE newsletter_id = $1 AND kind = $2 AND status = 'current'
            RETURNING object_key"#,
            id.as_uuid(),
            kind.as_str(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| {
            format!(
                "failed to replace the {} of {}",
                kind.as_str(),
                id.as_uuid()
            )
        })?
        .map(ObjectKey::new)
        .transpose()
        .with_context(|| format!("an image of {} is stored with an invalid key", id.as_uuid()))
    }
}

impl NewsletterPurgePort for NewsletterDatastore {
    #[tracing::instrument(name = "Take a purge step in the database", skip_all)]
    async fn purge_next(
        &self,
        actor: &Actor,
        purgeable_before: DateTime<Utc>,
        chunk_size: NonZeroU32,
    ) -> Result<Option<PurgeStep>, anyhow::Error> {
        let mut tx = self.client.begin_transaction().await?;

        // Unfinished Newsletters come first, so a stopped purge is finished before the next starts.
        let unfinished = sqlx::query_scalar!(
            r#"SELECT n.id FROM newsletters n
            WHERE n.status = 'purged' AND EXISTS (
                SELECT 1 FROM subscriptions s
                WHERE s.newsletter_id = n.id AND s.status IN ('pending', 'confirmed')
            )
            ORDER BY n.id
            LIMIT 1
            FOR NO KEY UPDATE OF n SKIP LOCKED"#,
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to look for purged newsletters with live subscriptions")?;
        if let Some(id) = unfinished {
            // Empty if another worker Closed the last of them between the look and the lock.
            let live = Self::lock_live_subscriptions(&mut tx, id, Some(chunk_size)).await?;
            let newsletter_id = NewsletterId::from(id);
            if !live.is_empty() {
                let event = AuditEvent::now(
                    actor.clone(),
                    AuditAction::NewsletterSubscriptionsClosed,
                    Resource::newsletter(&newsletter_id),
                )
                .with_detail("closed_subscriptions", live.len().to_string());
                audit::record(&mut tx, &event).await?;
            }
            let closed_subscriptions = Self::close_subscriptions(&mut tx, id, &live).await?;
            tx.commit()
                .await
                .with_context(|| format!("failed to commit closing subscriptions of {id}"))?;
            return Ok(Some(PurgeStep {
                newsletter_id,
                purged: false,
                closed_subscriptions,
            }));
        }

        // Postgres checks the condition again on the row it locks, so a Newsletter Restored since
        // the statement began is not returned.
        let due = sqlx::query_scalar!(
            r#"SELECT id FROM newsletters
            WHERE status = 'deleted' AND deleted_at < $1
            ORDER BY deleted_at, id
            LIMIT 1
            FOR NO KEY UPDATE SKIP LOCKED"#,
            purgeable_before,
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to look for permanently deleted newsletters")?;
        let Some(id) = due else {
            return Ok(None);
        };
        let closed_subscriptions =
            Self::purge(&mut tx, id, actor, Utc::now(), Some(chunk_size)).await?;
        tx.commit()
            .await
            .with_context(|| format!("failed to commit the purge of newsletter {id}"))?;
        Ok(Some(PurgeStep {
            newsletter_id: NewsletterId::from(id),
            purged: true,
            closed_subscriptions,
        }))
    }
}
