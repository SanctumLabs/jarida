use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::access_datastore::{
    AcceptInviteStoreError, AccessDatastorePort, ConsumeVerificationError, InsertOwnerError,
    InsertPublisherError, InviteDelivery, InviteState, RemoveAccountStoreError, RequestOutcome,
    RotateOutcome, SaveInviteError, SaveProfileError, StartSessionError, StoredRefreshToken,
    StoredVerification, TakeOverSignUpError, UnpublishCause, VerificationDelivery,
    VerificationState,
};
use crate::domain::access::ports::dto::publisher::PublisherDetail;
use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
use crate::domain::access::values::{
    AccountStatus, Country, DisplayName, InviteToken, LegalName, Organisation, PasswordHash,
    PublisherDescription, RefreshToken, ReviewStatus, Role, VerificationToken, Website,
};
use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::outbox::values::{OutboxMessage, OutboxPayload};
use crate::domain::shared::ids::{AccountId, NewsletterId};
use crate::domain::shared::values::email::EmailAddress;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::outbox_datastore::insert_outbox_message;
use crate::outbound::datastore::{audit, tokens};
use crate::outbound::outbox::access_codec::JsonAccessCodec;
use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// The unique index on `lower(accounts.email)`.
const ACCOUNTS_EMAIL_KEY: &str = "accounts_email_key";

/// A PostgreSQL-backed implementation of the [`AccessDatastorePort`] trait.
///
/// Accounts live in `accounts`, their Password Credentials in `credentials`, Invites in
/// `invites`, Sessions in `sessions` and their Refresh Tokens in `refresh_tokens`. A Publisher's
/// Profile lives in `publisher_profiles`, their Verification Tokens in `verification_tokens`, and
/// sign-ups and resends are counted in `verification_requests`. Invite, Verification and Refresh
/// Tokens are stored only as their SHA-256 digests ([`tokens::digest`]).
///
/// Every write that takes an [`AuditEvent`] runs in one transaction that first records the
/// event ([`audit::record`], which also tags the transaction with the Actor for the Change
/// Record triggers), then makes the change.
///
/// Locks are taken in one order, accounts, then invites, then sessions, then refresh tokens, so
/// concurrent writes wait for each other instead of deadlocking. Account rows are locked
/// `FOR NO KEY UPDATE`: it excludes every other writer of the row as `FOR UPDATE` does, but not
/// the `FOR KEY SHARE` lock that inserting a row that references the Account (an Audit Event
/// naming it as Actor, an Invite it sent) takes, which would otherwise deadlock with it.
///
/// Starting a Session locks the Account and its password Credential `FOR SHARE` while it checks
/// them, so it waits for, and is waited for by, a password reset or a removal of the Account,
/// which lock the Account `FOR NO KEY UPDATE` first.
///
/// Every write to a Publisher records its event, then locks the Publisher Profile row
/// `FOR UPDATE` (checking its version), then the Publisher's Newsletters `FOR NO KEY UPDATE` in
/// id order. A review records the email it owes in `outbox_messages` only after the Profile's
/// lock, so the outbox numbers the Review Emails of one Profile in the order they commit. A
/// Newsletter write by the Publisher locks the Profile `FOR SHARE` before any Newsletter row, so
/// it and a suspension or removal wait for each other instead of deadlocking.
#[derive(Debug, Clone)]
pub struct AccessDatastore {
    /// Reference to the database client used to communicate with the PostgreSQL database.
    client: PostgresClient,
}

/// An `accounts` row.
struct AccountRow {
    id: Uuid,
    email: String,
    role: String,
    status: String,
}

impl TryFrom<AccountRow> for Account {
    type Error = anyhow::Error;

    fn try_from(row: AccountRow) -> Result<Self, Self::Error> {
        let context = || format!("account {} is stored with invalid data", row.id);
        Ok(Account::restore(
            AccountId::from(row.id),
            EmailAddress::new(&row.email).with_context(context)?,
            Role::try_from(row.role.as_str()).with_context(context)?,
            AccountStatus::try_from(row.status.as_str()).with_context(context)?,
        ))
    }
}

/// A `publisher_profiles` row.
struct ProfileRow {
    account_id: Uuid,
    display_name: String,
    legal_name: Option<String>,
    organisation: Option<String>,
    website: Option<String>,
    description: Option<String>,
    country: Option<String>,
    review_status: String,
    status_before_suspend: Option<String>,
    re_review_pending: bool,
    review_requested_at: Option<DateTime<Utc>>,
    version: i64,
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

/// A Profile's version as stored. The column is a `bigint` with a check that it is not
/// negative.
fn stored_version(version: u64) -> Result<i64, anyhow::Error> {
    i64::try_from(version).with_context(|| format!("profile version {version} is too large"))
}

/// A Profile's version as read from storage.
fn profile_version(stored: i64) -> Result<u64, anyhow::Error> {
    u64::try_from(stored).with_context(|| format!("profile version {stored} is negative"))
}

impl AccessDatastore {
    /// Records the outbox `message` on `tx`, so it commits with the writes it describes.
    async fn record_message(
        tx: &mut Transaction<'_, Postgres>,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<(), anyhow::Error> {
        let payload = JsonAccessCodec.encode(message.payload());
        insert_outbox_message(
            &mut *tx,
            &message.id(),
            message.payload().kind(),
            message.payload().subject_id(),
            &payload,
        )
        .await
    }

    /// Stores the Invite `message` owes, under the message's id, with only the digest of `token`.
    async fn insert_invite(
        tx: &mut Transaction<'_, Postgres>,
        account: &AccountId,
        message: &OutboxMessage<AccessOutbox>,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"INSERT INTO invites (id, account_id, token_hash, invited_by, expires_at)
            VALUES ($1, $2, $3, $4, $5)"#,
            message.id().as_uuid(),
            account.as_uuid(),
            tokens::digest(token.as_ref()),
            invited_by.as_uuid(),
            expires_at,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to store an invite of account {}", account.as_uuid()))?;
        Self::record_message(tx, message).await
    }

    /// Creates a new instance of [`AccessDatastore`].
    ///
    /// # Arguments
    /// * `client` - A configured [`PostgresClient`] instance.
    pub fn new(client: PostgresClient) -> Self {
        Self { client }
    }

    async fn begin(&self) -> Result<Transaction<'static, Postgres>, anyhow::Error> {
        self.client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")
    }

    /// Locks an Account's row until `tx` ends and reads its stored status, if it is stored.
    #[tracing::instrument(
        name = "Lock an account row in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn lock_account(
        tx: &mut Transaction<'_, Postgres>,
        id: &AccountId,
    ) -> Result<Option<AccountStatus>, anyhow::Error> {
        let status = sqlx::query_scalar!(
            r#"SELECT status FROM accounts WHERE id = $1 FOR NO KEY UPDATE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("failed to lock account {}", id.as_uuid()))?;

        status
            .map(|status| {
                AccountStatus::try_from(status.as_str()).with_context(|| {
                    format!("account {} is stored with invalid data", id.as_uuid())
                })
            })
            .transpose()
    }

    /// Inserts a new Account.
    async fn insert_account(
        tx: &mut Transaction<'_, Postgres>,
        account: &Account,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"INSERT INTO accounts (id, email, role, status) VALUES ($1, $2, $3, $4)"#,
            account.id().as_uuid(),
            account.email().as_ref(),
            account.role().as_str(),
            account.status().as_str(),
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Inserts `account`, or updates it if it is already stored. Fails with a unique violation of
    /// [`ACCOUNTS_EMAIL_KEY`] if it is new and another Account has its Email Address.
    #[tracing::instrument(
        name = "Save an account in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn save_account(
        tx: &mut Transaction<'_, Postgres>,
        account: &Account,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"INSERT INTO accounts (id, email, role, status) VALUES ($1, $2, $3, $4)
            ON CONFLICT (id) DO UPDATE
            SET email = EXCLUDED.email, role = EXCLUDED.role, status = EXCLUDED.status,
                updated_at = now()"#,
            account.id().as_uuid(),
            account.email().as_ref(),
            account.role().as_str(),
            account.status().as_str(),
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Updates a stored Account.
    #[tracing::instrument(
        name = "Update an account in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn update_account(
        tx: &mut Transaction<'_, Postgres>,
        account: &Account,
    ) -> Result<(), anyhow::Error> {
        let updated = sqlx::query!(
            r#"UPDATE accounts SET email = $2, role = $3, status = $4, updated_at = now()
            WHERE id = $1"#,
            account.id().as_uuid(),
            account.email().as_ref(),
            account.role().as_str(),
            account.status().as_str(),
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to update account {}", account.id().as_uuid()))?;

        if updated.rows_affected() != 1 {
            bail!("account {} is not stored", account.id().as_uuid());
        }
        Ok(())
    }

    /// Stores the Account's password Credential, replacing the one it has.
    #[tracing::instrument(
        name = "Save a password credential in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn save_password(
        tx: &mut Transaction<'_, Postgres>,
        id: &AccountId,
        hash: &PasswordHash,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"INSERT INTO credentials (id, account_id, kind, password_hash)
            VALUES ($1, $2, 'password', $3)
            ON CONFLICT (account_id) WHERE kind = 'password' DO UPDATE
            SET password_hash = EXCLUDED.password_hash, updated_at = now()"#,
            Uuid::new_v4(),
            id.as_uuid(),
            hash.as_ref(),
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to save the password of account {}", id.as_uuid()))?;
        Ok(())
    }

    /// Revokes the Account's usable Invites: those neither used, revoked nor expired.
    #[tracing::instrument(
        name = "Revoke the usable invites of an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn revoke_usable_invites(
        tx: &mut Transaction<'_, Postgres>,
        id: &AccountId,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"UPDATE invites SET revoked_at = now()
            WHERE account_id = $1 AND used_at IS NULL AND revoked_at IS NULL AND $2 < expires_at"#,
            id.as_uuid(),
            Utc::now(),
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to revoke the invites of account {}", id.as_uuid()))?;
        Ok(())
    }

    /// Revokes every Session of the Account, and their Refresh Tokens.
    #[tracing::instrument(
        name = "Revoke the sessions of an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn revoke_account_sessions(
        tx: &mut Transaction<'_, Postgres>,
        id: &AccountId,
    ) -> Result<(), anyhow::Error> {
        let context = || format!("failed to revoke the sessions of account {}", id.as_uuid());
        sqlx::query!(
            r#"UPDATE sessions SET revoked_at = now() WHERE account_id = $1 AND revoked_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut **tx)
        .await
        .with_context(context)?;
        sqlx::query!(
            r#"UPDATE refresh_tokens SET revoked_at = now()
            WHERE account_id = $1 AND revoked_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut **tx)
        .await
        .with_context(context)?;
        Ok(())
    }

    /// Stores a Refresh Token of a Session.
    async fn insert_refresh_token(
        tx: &mut Transaction<'_, Postgres>,
        session_id: Uuid,
        account_id: Uuid,
        token: &RefreshToken,
        expires_at: DateTime<Utc>,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"INSERT INTO refresh_tokens (id, session_id, account_id, token_hash, expires_at)
            VALUES ($1, $2, $3, $4, $5)"#,
            Uuid::new_v4(),
            session_id,
            account_id,
            tokens::digest(token.as_ref()),
            expires_at,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to store a refresh token of session {session_id}"))?;
        Ok(())
    }

    /// Inserts a new Publisher Profile.
    async fn insert_profile(
        tx: &mut Transaction<'_, Postgres>,
        profile: &PublisherProfile,
    ) -> Result<(), anyhow::Error> {
        let id = profile.account_id.as_uuid();
        sqlx::query!(
            r#"INSERT INTO publisher_profiles
                (account_id, display_name, legal_name, organisation, website, description,
                 country, review_status, status_before_suspend, re_review_pending,
                 review_requested_at, version)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)"#,
            id,
            profile.display_name.as_ref(),
            profile.legal_name.as_ref().map(AsRef::as_ref),
            profile.organisation.as_ref().map(AsRef::as_ref),
            profile.website.as_ref().map(AsRef::as_ref),
            profile.description.as_ref().map(AsRef::as_ref),
            profile.country.as_ref().map(AsRef::as_ref),
            profile.review_status.as_str(),
            profile.status_before_suspend.map(|s| s.as_str()),
            profile.re_review_pending,
            profile.review_requested_at,
            stored_version(profile.version)?,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to insert the profile of account {id}"))?;
        Ok(())
    }

    /// Writes every field of a stored Publisher Profile, its version included.
    #[tracing::instrument(
        name = "Update a publisher profile in the database",
        skip_all,
        fields(account_id = %profile.account_id.as_uuid())
    )]
    async fn update_profile(
        tx: &mut Transaction<'_, Postgres>,
        profile: &PublisherProfile,
    ) -> Result<(), anyhow::Error> {
        let id = profile.account_id.as_uuid();
        let updated = sqlx::query!(
            r#"UPDATE publisher_profiles SET
                display_name = $2, legal_name = $3, organisation = $4, website = $5,
                description = $6, country = $7, review_status = $8, status_before_suspend = $9,
                re_review_pending = $10, review_requested_at = $11, version = $12,
                updated_at = now()
            WHERE account_id = $1"#,
            id,
            profile.display_name.as_ref(),
            profile.legal_name.as_ref().map(AsRef::as_ref),
            profile.organisation.as_ref().map(AsRef::as_ref),
            profile.website.as_ref().map(AsRef::as_ref),
            profile.description.as_ref().map(AsRef::as_ref),
            profile.country.as_ref().map(AsRef::as_ref),
            profile.review_status.as_str(),
            profile.status_before_suspend.map(|s| s.as_str()),
            profile.re_review_pending,
            profile.review_requested_at,
            stored_version(profile.version)?,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to update the profile of account {id}"))?;

        if updated.rows_affected() != 1 {
            bail!("the profile of account {id} is not stored");
        }
        Ok(())
    }

    /// Locks the Publisher Profile's row `FOR UPDATE` until `tx` ends and checks that its stored
    /// version is still `expected_version`, the one `profile` was read at.
    #[tracing::instrument(
        name = "Lock a publisher profile row in the database",
        skip_all,
        fields(account_id = %profile.account_id.as_uuid())
    )]
    async fn lock_profile_at(
        tx: &mut Transaction<'_, Postgres>,
        profile: &PublisherProfile,
        expected_version: u64,
    ) -> Result<(), SaveProfileError> {
        let id = profile.account_id.as_uuid();
        if expected_version.checked_add(1) != Some(profile.version) {
            return Err(anyhow!(
                "the profile of account {id} is at version {}, not one past {expected_version}",
                profile.version
            )
            .into());
        }

        let stored = Self::lock_profile(tx, &profile.account_id)
            .await?
            .ok_or_else(|| anyhow!("the profile of account {id} is not stored"))?;
        if stored != expected_version {
            tracing::debug!(stored, expected_version, "profile changed concurrently");
            return Err(SaveProfileError::Changed);
        }
        Ok(())
    }

    /// Locks the Account's Publisher Profile row `FOR UPDATE` until `tx` ends and reads its
    /// version, if it has a Profile. A Newsletter write by the Publisher locks it `FOR SHARE`
    /// first, so it waits for this transaction, and this one for it.
    async fn lock_profile(
        tx: &mut Transaction<'_, Postgres>,
        id: &AccountId,
    ) -> Result<Option<u64>, anyhow::Error> {
        let version = sqlx::query_scalar!(
            r#"SELECT version FROM publisher_profiles WHERE account_id = $1 FOR UPDATE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("failed to lock the profile of account {}", id.as_uuid()))?;

        version.map(profile_version).transpose()
    }

    /// Unpublishes every Published Newsletter that `owner` owns, keeping their Subscriptions,
    /// and records one `newsletter.unpublished` event per Newsletter after `cause`'s event. The
    /// caller already locked the owner's Publisher Profile. Returns the Newsletters it
    /// unpublished.
    #[tracing::instrument(
        name = "Unpublish the newsletters of a publisher in the database",
        skip_all,
        fields(account_id = %owner.as_uuid(), cause = cause.as_str())
    )]
    async fn unpublish_owned(
        tx: &mut Transaction<'_, Postgres>,
        owner: &AccountId,
        cause: UnpublishCause,
        event: &AuditEvent,
    ) -> Result<Vec<NewsletterId>, anyhow::Error> {
        // Every Newsletter the owner has, locked in one statement in id order as other
        // Newsletter writes lock them. The status is read from the locked row, so a write that
        // committed while this waited is seen.
        let owned = sqlx::query!(
            r#"SELECT id, status FROM newsletters WHERE owner_id = $1 ORDER BY id
            FOR NO KEY UPDATE"#,
            owner.as_uuid(),
        )
        .fetch_all(&mut **tx)
        .await
        .with_context(|| {
            format!(
                "failed to lock the newsletters of account {}",
                owner.as_uuid()
            )
        })?;
        let published: Vec<Uuid> = owned
            .into_iter()
            .filter(|n| n.status == NewsletterStatus::Published.as_str())
            .map(|n| n.id)
            .collect();

        let mut unpublished = Vec::with_capacity(published.len());
        for id in &published {
            let id = NewsletterId::from(*id);
            audit::record(tx, &cause.event(event, &id)).await?;
            unpublished.push(id);
        }
        let updated = sqlx::query!(
            r#"UPDATE newsletters SET status = 'unpublished', updated_at = now()
            WHERE id = ANY($1)"#,
            &published,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| {
            format!(
                "failed to unpublish the newsletters of account {}",
                owner.as_uuid()
            )
        })?;
        anyhow::ensure!(
            u64::try_from(published.len()).ok() == Some(updated.rows_affected()),
            "unpublished {} newsletters of account {}, but recorded {}",
            updated.rows_affected(),
            owner.as_uuid(),
            published.len()
        );
        Ok(unpublished)
    }

    /// Stores a Verification Token of the Account, as its digest, under `token_id`: the id of the
    /// outbox message that owes its email, so the relay finds it by that id.
    async fn insert_verification_token(
        tx: &mut Transaction<'_, Postgres>,
        token_id: Uuid,
        id: &AccountId,
        token: &VerificationToken,
        expires_at: DateTime<Utc>,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"INSERT INTO verification_tokens (id, token_hash, account_id, expires_at)
            VALUES ($1, $2, $3, $4)"#,
            token_id,
            tokens::digest(token.as_ref()),
            id.as_uuid(),
            expires_at,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| {
            format!(
                "failed to store a verification token of account {}",
                id.as_uuid()
            )
        })?;
        Ok(())
    }
}

impl AccessDatastorePort for AccessDatastore {
    #[tracing::instrument(name = "Find an account by email in the database", skip_all)]
    async fn find_account_by_email(
        &self,
        email: &EmailAddress,
    ) -> Result<Option<Account>, anyhow::Error> {
        sqlx::query_as!(
            AccountRow,
            r#"SELECT id, email, role, status FROM accounts WHERE lower(email) = lower($1)"#,
            email.as_ref(),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up an account by email address")?
        .map(Account::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "Find an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn find_account(&self, id: &AccountId) -> Result<Option<Account>, anyhow::Error> {
        sqlx::query_as!(
            AccountRow,
            r#"SELECT id, email, role, status FROM accounts WHERE id = $1"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up account {}", id.as_uuid()))?
        .map(Account::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "Find the password hash of an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn find_password_hash(
        &self,
        id: &AccountId,
    ) -> Result<Option<PasswordHash>, anyhow::Error> {
        let hash = sqlx::query_scalar!(
            r#"SELECT password_hash AS "password_hash!" FROM credentials
            WHERE account_id = $1 AND kind = 'password'"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up the password of account {}", id.as_uuid()))?;

        Ok(hash.map(PasswordHash::new))
    }

    #[tracing::instrument(name = "List accounts in the database", skip_all)]
    async fn list_accounts(&self) -> Result<Vec<Account>, anyhow::Error> {
        sqlx::query_as!(
            AccountRow,
            r#"SELECT id, email, role, status FROM accounts ORDER BY created_at, id"#,
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to list accounts")?
        .into_iter()
        .map(Account::try_from)
        .collect()
    }

    #[tracing::instrument(
        name = "Insert an owner in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn insert_owner(
        &self,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> Result<(), InsertOwnerError> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;

        Self::insert_account(&mut tx, account).await.map_err(|e| {
            if is_unique_violation_of(&e, ACCOUNTS_EMAIL_KEY) {
                tracing::debug!("an account with the email address already exists");
                InsertOwnerError::EmailTaken
            } else {
                anyhow!(e)
                    .context(format!(
                        "failed to insert account {}",
                        account.id().as_uuid()
                    ))
                    .into()
            }
        })?;
        Self::save_password(&mut tx, &account.id(), hash).await?;

        tx.commit().await.context("failed to commit the owner")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Save an invite in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn save_invite(
        &self,
        account: &Account,
        read_status: Option<AccountStatus>,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<(), SaveInviteError> {
        let mut tx = self.begin().await?;

        // The caller read the Account before this transaction. If its status changed since (its
        // Invite was accepted, or it was removed), storing it as Invited would undo that.
        let stored = Self::lock_account(&mut tx, &account.id()).await?;
        if stored != read_status {
            tracing::debug!(?stored, ?read_status, "account changed concurrently");
            return Err(SaveInviteError::StatusChanged);
        }

        audit::record(&mut tx, event).await?;
        Self::save_account(&mut tx, account).await.map_err(|e| {
            if is_unique_violation_of(&e, ACCOUNTS_EMAIL_KEY) {
                // A concurrent first Invite of the same email stored its Account first.
                tracing::debug!("an account with the email address already exists");
                SaveInviteError::EmailTaken
            } else {
                anyhow!(e)
                    .context(format!("failed to save account {}", account.id().as_uuid()))
                    .into()
            }
        })?;
        Self::revoke_usable_invites(&mut tx, &account.id()).await?;
        Self::insert_invite(
            &mut tx,
            &account.id(),
            message,
            token,
            invited_by,
            expires_at,
        )
        .await?;

        tx.commit().await.context("failed to commit the invite")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Take over an abandoned publisher sign-up in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn take_over_abandoned_sign_up(
        &self,
        account: &Account,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<(), TakeOverSignUpError> {
        let id = account.id();
        let mut tx = self.begin().await?;

        // A resend and a verification lock the Account's row too, so neither can commit a live
        // token or an activation between these checks and the takeover.
        let stored = sqlx::query!(
            r#"SELECT role, status FROM accounts WHERE id = $1 FOR NO KEY UPDATE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock account {}", id.as_uuid()))?;
        if !stored.is_some_and(|row| row.role == "publisher" && row.status == "unverified") {
            tracing::debug!("the account is no longer an unverified publisher");
            return Err(TakeOverSignUpError::StatusChanged);
        }

        let live = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                SELECT 1 FROM verification_tokens
                WHERE account_id = $1 AND used_at IS NULL AND replaced_at IS NULL
                  AND expires_at > $2
            ) AS "live!""#,
            id.as_uuid(),
            now,
        )
        .fetch_one(&mut *tx)
        .await
        .context("failed to look up the live verification tokens")?;
        if live {
            tracing::debug!("the sign-up still has a live verification link");
            return Err(TakeOverSignUpError::SignUpPending);
        }

        // An Unverified Account never logged in, so it cannot own a Newsletter; never delete
        // the Profile of one that somehow does.
        let owns = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM newsletters WHERE owner_id = $1) AS "owns!""#,
            id.as_uuid(),
        )
        .fetch_one(&mut *tx)
        .await
        .context("failed to look up the newsletters of the account")?;
        if owns {
            return Err(anyhow!(
                "unverified account {} owns newsletters; not taking it over",
                id.as_uuid()
            )
            .into());
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"UPDATE verification_tokens SET replaced_at = now()
            WHERE account_id = $1 AND used_at IS NULL AND replaced_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to replace the verification tokens of account {}",
                id.as_uuid()
            )
        })?;
        sqlx::query!(
            r#"DELETE FROM publisher_profiles WHERE account_id = $1"#,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to delete the profile of account {}", id.as_uuid()))?;
        Self::save_account(&mut tx, account)
            .await
            .with_context(|| format!("failed to save account {}", id.as_uuid()))?;
        Self::revoke_usable_invites(&mut tx, &id).await?;
        Self::insert_invite(&mut tx, &id, message, token, invited_by, expires_at).await?;

        tx.commit().await.context("failed to commit the takeover")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Revoke the invites of an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn revoke_invites(
        &self,
        id: &AccountId,
        event: &AuditEvent,
    ) -> Result<(), anyhow::Error> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;
        Self::revoke_usable_invites(&mut tx, id).await?;
        tx.commit()
            .await
            .context("failed to commit the invite revocation")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Find an invite for delivery in the database",
        skip_all,
        fields(invite_id = %id)
    )]
    async fn find_invite_for_delivery(
        &self,
        id: Uuid,
        token: &InviteToken,
    ) -> Result<Option<InviteDelivery>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT a.email,
                (i.used_at IS NOT NULL) AS "accepted!",
                (i.revoked_at IS NOT NULL) AS "revoked!",
                (i.expires_at <= now()) AS "expired!",
                (i.token_hash = $2) AS "token_matches!"
            FROM invites i
            JOIN accounts a ON a.id = i.account_id
            WHERE i.id = $1"#,
            id,
            tokens::digest(token.as_ref()),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up an invite for delivery")?;

        let Some(row) = row else {
            return Ok(None);
        };
        let state = if row.accepted {
            InviteState::Accepted
        } else if row.revoked {
            InviteState::Revoked
        } else if row.expired {
            InviteState::Expired
        } else {
            InviteState::Usable
        };
        Ok(Some(InviteDelivery {
            email: EmailAddress::new(&row.email)
                .context("the stored email address of an invited account is invalid")?,
            state,
            token_matches: row.token_matches,
        }))
    }

    #[tracing::instrument(
        name = "Find a verification token for delivery in the database",
        skip_all,
        fields(verification_token_id = %id)
    )]
    async fn find_verification_for_delivery(
        &self,
        id: Uuid,
        token: &VerificationToken,
    ) -> Result<Option<VerificationDelivery>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT a.id, a.email, a.role, a.status,
                (t.used_at IS NOT NULL) AS "used!",
                (t.replaced_at IS NOT NULL) AS "replaced!",
                (t.expires_at <= now()) AS "expired!",
                (t.token_hash = $2) AS "token_matches!"
            FROM verification_tokens t
            JOIN accounts a ON a.id = t.account_id
            WHERE t.id = $1"#,
            id,
            tokens::digest(token.as_ref()),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up a verification token for delivery")?;

        let Some(row) = row else {
            return Ok(None);
        };
        let state = if row.used {
            VerificationState::Used
        } else if row.replaced {
            VerificationState::Replaced
        } else if row.expired {
            VerificationState::Expired
        } else {
            VerificationState::Usable
        };
        let account = Account::try_from(AccountRow {
            id: row.id,
            email: row.email,
            role: row.role,
            status: row.status,
        })?;
        Ok(Some(VerificationDelivery {
            account,
            state,
            token_matches: row.token_matches,
        }))
    }

    #[tracing::instrument(name = "Find a usable invite in the database", skip_all)]
    async fn find_usable_invite(
        &self,
        token: &InviteToken,
        now: DateTime<Utc>,
    ) -> Result<Option<(InviteId, Account)>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT i.id AS invite_id, a.id, a.email, a.role, a.status
            FROM invites i
            JOIN accounts a ON a.id = i.account_id
            WHERE i.token_hash = $1
              AND i.used_at IS NULL AND i.revoked_at IS NULL AND $2 < i.expires_at"#,
            tokens::digest(token.as_ref()),
            now,
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up an invite")?;

        let Some(row) = row else {
            return Ok(None);
        };
        let account = Account::try_from(AccountRow {
            id: row.id,
            email: row.email,
            role: row.role,
            status: row.status,
        })?;
        Ok(Some((InviteId::from(row.invite_id), account)))
    }

    #[tracing::instrument(
        name = "Accept an invite in the database",
        skip_all,
        fields(
            invite_id = %invite.as_uuid(),
            account_id = %account.id().as_uuid(),
        )
    )]
    async fn accept_invite(
        &self,
        invite: InviteId,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> Result<(), AcceptInviteStoreError> {
        let mut tx = self.begin().await?;

        // Accounts before invites, as every other write that touches both.
        Self::lock_account(&mut tx, &account.id()).await?;
        let stored = sqlx::query!(
            r#"SELECT used_at, revoked_at, expires_at FROM invites
            WHERE id = $1 AND account_id = $2
            FOR UPDATE"#,
            invite.as_uuid(),
            account.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock invite {}", invite.as_uuid()))?;

        let usable = stored.is_some_and(|i| {
            i.used_at.is_none() && i.revoked_at.is_none() && Utc::now() < i.expires_at
        });
        if !usable {
            tracing::debug!("invite is no longer usable");
            return Err(AcceptInviteStoreError::NoLongerUsable);
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"UPDATE invites SET used_at = now() WHERE id = $1"#,
            invite.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to mark invite {} used", invite.as_uuid()))?;
        Self::save_password(&mut tx, &account.id(), hash).await?;
        Self::update_account(&mut tx, account).await?;
        // An Account invited again after a removal starts with no Session from before.
        Self::revoke_account_sessions(&mut tx, &account.id()).await?;

        tx.commit()
            .await
            .context("failed to commit the accepted invite")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Remove an account in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn remove_account(
        &self,
        account: &Account,
        event: &AuditEvent,
    ) -> Result<(), RemoveAccountStoreError> {
        let mut tx = self.begin().await?;

        // Lock every Active Owner, so concurrent removals count them one at a time.
        let owners = sqlx::query_scalar!(
            r#"SELECT id FROM accounts WHERE role = 'owner' AND status = 'active'
            ORDER BY id
            FOR NO KEY UPDATE"#,
        )
        .fetch_all(&mut *tx)
        .await
        .context("failed to lock the active owners")?;

        if owners == [account.id().as_uuid()] {
            tracing::debug!("refused to remove the last active owner");
            return Err(RemoveAccountStoreError::LastOwner);
        }
        // An Admin is not among the Owners locked above. Locking the Account makes a concurrent
        // login wait, so its Session is either started before this, and revoked below, or
        // refused after it.
        Self::lock_account(&mut tx, &account.id()).await?;

        audit::record(&mut tx, event).await?;
        Self::update_account(&mut tx, account).await?;
        Self::revoke_usable_invites(&mut tx, &account.id()).await?;
        Self::revoke_account_sessions(&mut tx, &account.id()).await?;
        if account.role() == Role::Publisher {
            // Under the locks a suspension takes, in its order: the Profile, then the
            // Newsletters.
            Self::lock_profile(&mut tx, &account.id()).await?;
            Self::unpublish_owned(&mut tx, &account.id(), UnpublishCause::OwnerRemoved, event)
                .await?;
        }

        tx.commit().await.context("failed to commit the removal")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Set the password of an account in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn set_password(
        &self,
        id: &AccountId,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> Result<(), anyhow::Error> {
        let mut tx = self.begin().await?;
        // Makes a concurrent login wait, so its Session is either started before this, and
        // revoked below, or refused after it for checking the old password.
        Self::lock_account(&mut tx, id).await?;
        audit::record(&mut tx, event).await?;
        Self::save_password(&mut tx, id, hash).await?;
        Self::revoke_account_sessions(&mut tx, id).await?;
        tx.commit()
            .await
            .context("failed to commit the new password")?;
        Ok(())
    }

    #[tracing::instrument(name = "Record a login attempt in the database", skip_all)]
    async fn record_login_attempt(
        &self,
        email: &EmailAddress,
        at: DateTime<Utc>,
        prune_before: DateTime<Utc>,
    ) -> Result<LoginAttemptId, anyhow::Error> {
        sqlx::query!(
            r#"DELETE FROM login_attempts WHERE attempted_at < $1"#,
            prune_before,
        )
        .execute(self.client.pool())
        .await
        .context("failed to prune old login attempts")?;

        let id = LoginAttemptId::new();
        sqlx::query!(
            r#"INSERT INTO login_attempts (id, email, attempted_at, succeeded)
            VALUES ($1, $2, $3, false)"#,
            id.as_uuid(),
            email.as_ref(),
            at,
        )
        .execute(self.client.pool())
        .await
        .context("failed to record a login attempt")?;
        Ok(id)
    }

    #[tracing::instrument(
        name = "Mark a login attempt succeeded in the database",
        skip_all,
        fields(login_attempt_id = %id.as_uuid())
    )]
    async fn mark_login_attempt_succeeded(&self, id: &LoginAttemptId) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"UPDATE login_attempts SET succeeded = true WHERE id = $1"#,
            id.as_uuid(),
        )
        .execute(self.client.pool())
        .await
        .with_context(|| format!("failed to mark login attempt {} succeeded", id.as_uuid()))?;
        Ok(())
    }

    #[tracing::instrument(name = "Find login failures in the database", skip_all)]
    async fn find_login_failures(
        &self,
        email: &EmailAddress,
        since: DateTime<Utc>,
    ) -> Result<Vec<DateTime<Utc>>, anyhow::Error> {
        sqlx::query_scalar!(
            r#"SELECT attempted_at FROM login_attempts
            WHERE lower(email) = lower($1) AND NOT succeeded AND attempted_at >= $2
            ORDER BY attempted_at"#,
            email.as_ref(),
            since,
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to look up login failures")
    }

    #[tracing::instrument(
        name = "Start a session in the database",
        skip_all,
        fields(
            account_id = %account_id.as_uuid(),
            session_id = %session_id.as_uuid(),
        )
    )]
    async fn start_session(
        &self,
        account_id: &AccountId,
        verified: &PasswordHash,
        session_id: &SessionId,
        refresh_token: &RefreshToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
    ) -> Result<(), StartSessionError> {
        let mut tx = self.begin().await?;

        // A reset or removal that commits while this waits for the locks changes the rows it
        // waited on, and Postgres checks the conditions again against the committed rows.
        let still_valid = sqlx::query_scalar!(
            r#"SELECT a.id FROM accounts a
            JOIN credentials c ON c.account_id = a.id AND c.kind = 'password'
            WHERE a.id = $1 AND a.status = 'active' AND c.password_hash = $2
            FOR SHARE OF a, c"#,
            account_id.as_uuid(),
            verified.as_ref(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock account {}", account_id.as_uuid()))?;
        if still_valid.is_none() {
            tracing::debug!("account is no longer active or its password changed");
            return Err(StartSessionError::NoLongerValid);
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"INSERT INTO sessions (id, account_id) VALUES ($1, $2)"#,
            session_id.as_uuid(),
            account_id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to store session {}", session_id.as_uuid()))?;
        Self::insert_refresh_token(
            &mut tx,
            session_id.as_uuid(),
            account_id.as_uuid(),
            refresh_token,
            expires_at,
        )
        .await?;
        tx.commit().await.context("failed to commit the session")?;
        Ok(())
    }

    #[tracing::instrument(name = "Find a refresh token in the database", skip_all)]
    async fn find_refresh_token(
        &self,
        token: &RefreshToken,
    ) -> Result<Option<StoredRefreshToken>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT t.session_id, t.account_id, t.expires_at,
                t.replaced_at IS NOT NULL AS "replaced!",
                (t.revoked_at IS NOT NULL OR s.revoked_at IS NOT NULL) AS "revoked!"
            FROM refresh_tokens t
            JOIN sessions s ON s.id = t.session_id
            WHERE t.token_hash = $1"#,
            tokens::digest(token.as_ref()),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up a refresh token")?;

        Ok(row.map(|row| StoredRefreshToken {
            session_id: SessionId::from(row.session_id),
            account_id: AccountId::from(row.account_id),
            expires_at: row.expires_at,
            replaced: row.replaced,
            revoked: row.revoked,
        }))
    }

    #[tracing::instrument(name = "Rotate a refresh token in the database", skip_all)]
    async fn rotate_refresh_token(
        &self,
        old: &RefreshToken,
        new: &RefreshToken,
        expires_at: DateTime<Utc>,
    ) -> Result<RotateOutcome, anyhow::Error> {
        let mut tx = self.begin().await?;
        let old_hash = tokens::digest(old.as_ref());

        // Lock the Session first, as revoking it does, so a rotation and a revocation of one
        // Session run one at a time, and so do two rotations.
        let session = sqlx::query!(
            r#"SELECT s.id, s.revoked_at FROM sessions s
            JOIN refresh_tokens t ON t.session_id = s.id
            WHERE t.token_hash = $1
            FOR UPDATE OF s"#,
            old_hash,
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to lock the session of a refresh token")?;
        if !session.is_some_and(|s| s.revoked_at.is_none()) {
            return Ok(RotateOutcome::NotCurrent);
        }

        let replaced = sqlx::query!(
            r#"UPDATE refresh_tokens SET replaced_at = now()
            WHERE token_hash = $1 AND replaced_at IS NULL AND revoked_at IS NULL
            RETURNING session_id, account_id"#,
            old_hash,
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to replace a refresh token")?;
        let Some(replaced) = replaced else {
            tracing::debug!("refresh token was no longer current");
            return Ok(RotateOutcome::NotCurrent);
        };

        Self::insert_refresh_token(
            &mut tx,
            replaced.session_id,
            replaced.account_id,
            new,
            expires_at,
        )
        .await?;
        tx.commit()
            .await
            .context("failed to commit the rotated refresh token")?;
        Ok(RotateOutcome::Rotated)
    }

    #[tracing::instrument(
        name = "Revoke a session in the database",
        skip_all,
        fields(session_id = %id.as_uuid())
    )]
    async fn revoke_session(
        &self,
        id: &SessionId,
        event: &AuditEvent,
    ) -> Result<(), anyhow::Error> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;
        let context = || format!("failed to revoke session {}", id.as_uuid());
        sqlx::query!(
            r#"UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(context)?;
        sqlx::query!(
            r#"UPDATE refresh_tokens SET revoked_at = now()
            WHERE session_id = $1 AND revoked_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(context)?;
        tx.commit()
            .await
            .context("failed to commit the session revocation")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Find the account of a live session in the database",
        skip_all,
        fields(session_id = %id.as_uuid())
    )]
    async fn find_live_session_account(
        &self,
        id: &SessionId,
    ) -> Result<Option<Account>, anyhow::Error> {
        sqlx::query_as!(
            AccountRow,
            r#"SELECT a.id, a.email, a.role, a.status
            FROM sessions s
            JOIN accounts a ON a.id = s.account_id
            WHERE s.id = $1 AND s.revoked_at IS NULL"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up session {}", id.as_uuid()))?
        .map(Account::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "Insert a publisher in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn insert_publisher(
        &self,
        account: &Account,
        profile: &PublisherProfile,
        token: &VerificationToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: Option<&OutboxMessage<AccessOutbox>>,
    ) -> Result<(), InsertPublisherError> {
        let mut tx = self.begin().await?;

        // The event's Actor is the new Account, which its foreign key needs stored first. The
        // transaction is tagged before that write, so its Change Record names the Actor too.
        audit::tag(&mut tx, event.actor()).await?;
        Self::insert_account(&mut tx, account).await.map_err(|e| {
            if is_unique_violation_of(&e, ACCOUNTS_EMAIL_KEY) {
                tracing::debug!("an account with the email address already exists");
                InsertPublisherError::EmailTaken
            } else {
                anyhow!(e)
                    .context(format!(
                        "failed to insert account {}",
                        account.id().as_uuid()
                    ))
                    .into()
            }
        })?;
        audit::record(&mut tx, event).await?;
        Self::insert_profile(&mut tx, profile).await?;
        // Without a message (over the limit) no email is owed, and the token gets an id of its
        // own that no message will ever have.
        let token_id = message.map_or_else(Uuid::new_v4, |m| m.id().as_uuid());
        Self::insert_verification_token(&mut tx, token_id, &account.id(), token, expires_at)
            .await?;
        if let Some(message) = message {
            Self::record_message(&mut tx, message).await?;
        }

        tx.commit()
            .await
            .context("failed to commit the publisher")?;
        Ok(())
    }

    #[tracing::instrument(name = "Find a verification token in the database", skip_all)]
    async fn find_verification(
        &self,
        token: &VerificationToken,
    ) -> Result<Option<StoredVerification>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT t.expires_at, a.id, a.email, a.role, a.status
            FROM verification_tokens t
            JOIN accounts a ON a.id = t.account_id
            WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.replaced_at IS NULL"#,
            tokens::digest(token.as_ref()),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up a verification token")?;

        let Some(row) = row else {
            return Ok(None);
        };
        let account = Account::try_from(AccountRow {
            id: row.id,
            email: row.email,
            role: row.role,
            status: row.status,
        })?;
        Ok(Some(StoredVerification {
            account,
            expires_at: row.expires_at,
        }))
    }

    #[tracing::instrument(
        name = "Consume a verification in the database",
        skip_all,
        fields(account_id = %account.id().as_uuid())
    )]
    async fn consume_verification(
        &self,
        token: &VerificationToken,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> Result<(), ConsumeVerificationError> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;

        // Guarded on the stored status: a concurrent use of the token that verified the Account
        // first holds the row until it commits, and Postgres then checks the condition again
        // against the row it committed.
        let updated = sqlx::query!(
            r#"UPDATE accounts SET email = $2, role = $3, status = $4, updated_at = now()
            WHERE id = $1 AND status = 'unverified'"#,
            account.id().as_uuid(),
            account.email().as_ref(),
            account.role().as_str(),
            account.status().as_str(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to verify account {}", account.id().as_uuid()))?;
        if updated.rows_affected() == 0 {
            tracing::debug!("account is no longer unverified");
            return Err(ConsumeVerificationError::AlreadyUsed);
        }

        // The Account's row is held now, and a resend holds it while it replaces tokens, so this
        // statement sees any resend that committed after the caller looked the token up. Locks
        // are taken Account first, then tokens, as a resend takes them.
        let usable = sqlx::query_scalar!(
            r#"SELECT used_at IS NULL AND replaced_at IS NULL AS "usable!"
            FROM verification_tokens
            WHERE token_hash = $1 AND account_id = $2
            FOR UPDATE"#,
            tokens::digest(token.as_ref()),
            account.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .context("failed to lock the verification token")?;
        if usable != Some(true) {
            // Dropping the transaction rolls back the Account's activation.
            tracing::debug!("the verification token was used or replaced since it was looked up");
            return Err(ConsumeVerificationError::AlreadyUsed);
        }

        Self::save_password(&mut tx, &account.id(), hash).await?;
        sqlx::query!(
            r#"UPDATE verification_tokens SET used_at = now()
            WHERE account_id = $1 AND used_at IS NULL"#,
            account.id().as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to mark the verification tokens of account {} used",
                account.id().as_uuid()
            )
        })?;

        tx.commit()
            .await
            .context("failed to commit the verification")?;
        Ok(())
    }

    #[tracing::instrument(name = "Delete old verification requests in the database", skip_all)]
    async fn delete_verification_requests_before(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, anyhow::Error> {
        let deleted = sqlx::query!(
            r#"DELETE FROM verification_requests WHERE requested_at < $1"#,
            before,
        )
        .execute(self.client.pool())
        .await
        .context("failed to delete old verification requests")?
        .rows_affected();
        Ok(deleted)
    }

    #[tracing::instrument(name = "Record a verification request in the database", skip_all)]
    async fn record_verification_request(
        &self,
        email: &EmailAddress,
        now: DateTime<Utc>,
        period_start: DateTime<Utc>,
        max: usize,
    ) -> Result<RequestOutcome, anyhow::Error> {
        let max = i64::try_from(max).context("the verification request limit is too large")?;
        let mut tx = self.begin().await?;

        // Requests for one address run one at a time, whether or not it has any rows yet, so
        // the count below cannot miss a concurrent request's insert. The lock ends with the
        // transaction.
        sqlx::query_scalar!(
            r#"SELECT true AS "locked!"
            FROM pg_advisory_xact_lock(hashtext('jarida.verification_requests'), hashtext(lower($1)))"#,
            email.as_ref(),
        )
        .fetch_one(&mut *tx)
        .await
        .context("failed to lock the verification requests of an address")?;

        // Requests before the period's start no longer count, so they are forgotten.
        sqlx::query!(
            r#"DELETE FROM verification_requests
            WHERE lower(email) = lower($1) AND requested_at < $2"#,
            email.as_ref(),
            period_start,
        )
        .execute(&mut *tx)
        .await
        .context("failed to prune old verification requests")?;

        let made = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM verification_requests
            WHERE lower(email) = lower($1) AND requested_at >= $2"#,
            email.as_ref(),
            period_start,
        )
        .fetch_one(&mut *tx)
        .await
        .context("failed to count verification requests")?;
        if made >= max {
            tracing::debug!("the address is over the verification request limit");
            return Ok(RequestOutcome::Limited);
        }

        sqlx::query!(
            r#"INSERT INTO verification_requests (email, requested_at) VALUES ($1, $2)"#,
            email.as_ref(),
            now,
        )
        .execute(&mut *tx)
        .await
        .context("failed to record a verification request")?;

        tx.commit()
            .await
            .context("failed to commit the verification request")?;
        Ok(RequestOutcome::Allowed)
    }

    #[tracing::instrument(
        name = "Replace a verification token in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn replace_verification_token(
        &self,
        id: &AccountId,
        token: &VerificationToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<(), anyhow::Error> {
        let mut tx = self.begin().await?;

        // Waits for, and is waited for by, a verification of the Account.
        let stored = Self::lock_account(&mut tx, id).await?;
        if stored != Some(AccountStatus::Unverified) {
            tracing::debug!(?stored, "account is no longer unverified");
            return Ok(());
        }

        audit::record(&mut tx, event).await?;
        sqlx::query!(
            r#"UPDATE verification_tokens SET replaced_at = now()
            WHERE account_id = $1 AND used_at IS NULL AND replaced_at IS NULL"#,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to replace the verification tokens of account {}",
                id.as_uuid()
            )
        })?;
        Self::insert_verification_token(&mut tx, message.id().as_uuid(), id, token, expires_at)
            .await?;
        Self::record_message(&mut tx, message).await?;

        tx.commit()
            .await
            .context("failed to commit the verification token")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Record an access outbox message in the database",
        skip_all,
        fields(message_id = %message.id().as_uuid())
    )]
    async fn enqueue_access_message(
        &self,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<(), anyhow::Error> {
        let mut tx = self.begin().await?;
        Self::record_message(&mut tx, message).await?;
        tx.commit()
            .await
            .context("failed to commit the outbox message")
    }

    #[tracing::instrument(
        name = "Find a publisher profile in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn find_publisher_profile(
        &self,
        id: &AccountId,
    ) -> Result<Option<PublisherProfile>, anyhow::Error> {
        sqlx::query_as!(
            ProfileRow,
            r#"SELECT account_id, display_name, legal_name, organisation, website, description,
                country, review_status, status_before_suspend, re_review_pending,
                review_requested_at, version
            FROM publisher_profiles WHERE account_id = $1"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up the profile of account {}", id.as_uuid()))?
        .map(PublisherProfile::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "Find a publisher in the database",
        skip_all,
        fields(account_id = %id.as_uuid())
    )]
    async fn find_publisher_detail(
        &self,
        id: &AccountId,
    ) -> Result<Option<PublisherDetail>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT a.email, a.created_at,
                p.account_id, p.display_name, p.legal_name, p.organisation, p.website,
                p.description, p.country, p.review_status, p.status_before_suspend,
                p.re_review_pending, p.review_requested_at, p.version
            FROM publisher_profiles p
            JOIN accounts a ON a.id = p.account_id
            WHERE p.account_id = $1 AND a.role = 'publisher' AND a.status <> 'removed'"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up publisher {}", id.as_uuid()))?;
        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("account {} is stored with invalid data", id.as_uuid());
        let email = EmailAddress::new(&row.email).with_context(context)?;
        let profile = PublisherProfile::try_from(ProfileRow {
            account_id: row.account_id,
            display_name: row.display_name,
            legal_name: row.legal_name,
            organisation: row.organisation,
            website: row.website,
            description: row.description,
            country: row.country,
            review_status: row.review_status,
            status_before_suspend: row.status_before_suspend,
            re_review_pending: row.re_review_pending,
            review_requested_at: row.review_requested_at,
            version: row.version,
        })?;

        let newsletters = sqlx::query!(
            r#"SELECT id, name, status FROM newsletters WHERE owner_id = $1 ORDER BY created_at, id"#,
            id.as_uuid(),
        )
        .fetch_all(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to list the newsletters of publisher {}",
                id.as_uuid()
            )
        })?
        .into_iter()
        .map(|n| {
            let context = || format!("newsletter {} is stored with invalid data", n.id);
            let purged = n.status == "purged";
            // A purged Newsletter is Permanently Deleted.
            let status = if purged {
                NewsletterStatus::Deleted
            } else {
                NewsletterStatus::try_from(n.status.as_str()).with_context(context)?
            };
            Ok(NewsletterSummary {
                id: NewsletterId::from(n.id),
                name: NewsletterName::new(&n.name).with_context(context)?,
                status,
                purged,
            })
        })
        .collect::<Result<Vec<_>, anyhow::Error>>()?;

        Ok(Some(PublisherDetail {
            profile,
            email,
            created_at: row.created_at,
            newsletters,
        }))
    }

    #[tracing::instrument(name = "List the publisher review queue in the database", skip_all)]
    async fn list_review_queue(
        &self,
        status: Option<ReviewStatus>,
        page: Page,
    ) -> Result<Vec<PublisherProfile>, anyhow::Error> {
        // Only Publishers: a former Publisher invited back as an Admin keeps their Profile row.
        // With no status: waiting for an Admin, re-reviews first. With one, that status alone, so
        // the first sort key is the same for every row and the rest orders them.
        sqlx::query_as!(
            ProfileRow,
            r#"SELECT p.account_id, p.display_name, p.legal_name, p.organisation, p.website,
                p.description, p.country, p.review_status, p.status_before_suspend,
                p.re_review_pending, p.review_requested_at, p.version
            FROM publisher_profiles p
            JOIN accounts a ON a.id = p.account_id
            WHERE a.role = 'publisher'
              AND a.status <> 'removed'
              AND CASE
                    WHEN $1::text IS NULL
                        THEN p.review_status IN ('awaiting_re_review', 'awaiting_review')
                    ELSE p.review_status = $1
                  END
            ORDER BY p.review_status = 'awaiting_review', p.review_requested_at, p.account_id
            LIMIT $2 OFFSET $3"#,
            status.map(|s| s.as_str()),
            i64::from(page.per_page()),
            i64::try_from(page.offset()).context("the page offset is too large")?,
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to list the publisher review queue")?
        .into_iter()
        .map(PublisherProfile::try_from)
        .collect()
    }

    #[tracing::instrument(
        name = "Save a publisher profile in the database",
        skip_all,
        fields(account_id = %profile.account_id.as_uuid())
    )]
    async fn save_profile(
        &self,
        profile: &PublisherProfile,
        event: &AuditEvent,
        expected_version: u64,
        message: Option<&OutboxMessage<AccessOutbox>>,
    ) -> Result<(), SaveProfileError> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;
        Self::lock_profile_at(&mut tx, profile, expected_version).await?;
        Self::update_profile(&mut tx, profile).await?;
        // Recorded under the Profile's lock, so the review emails of one Profile are numbered
        // in the order the reviews commit.
        if let Some(message) = message {
            Self::record_message(&mut tx, message).await?;
        }
        tx.commit()
            .await
            .context("failed to commit the publisher profile")?;
        Ok(())
    }

    #[tracing::instrument(
        name = "Suspend a publisher in the database",
        skip_all,
        fields(account_id = %profile.account_id.as_uuid())
    )]
    async fn suspend_publisher(
        &self,
        profile: &PublisherProfile,
        event: &AuditEvent,
        expected_version: u64,
        message: &OutboxMessage<AccessOutbox>,
    ) -> Result<Vec<NewsletterId>, SaveProfileError> {
        let mut tx = self.begin().await?;
        audit::record(&mut tx, event).await?;
        Self::lock_profile_at(&mut tx, profile, expected_version).await?;
        Self::update_profile(&mut tx, profile).await?;
        let unpublished = Self::unpublish_owned(
            &mut tx,
            &profile.account_id,
            UnpublishCause::Suspended,
            event,
        )
        .await?;
        // Under the Profile's lock, as in `save_profile`.
        Self::record_message(&mut tx, message).await?;
        tx.commit()
            .await
            .context("failed to commit the suspension")?;
        Ok(unpublished)
    }
}

fn is_unique_violation_of(err: &sqlx::Error, constraint: &str) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db_err)
            if db_err.is_unique_violation() && db_err.constraint() == Some(constraint)
    )
}
