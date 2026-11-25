use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::ports::access_datastore::{
    AcceptInviteStoreError, AccessDatastorePort, ConsumeVerificationError, InsertOwnerError,
    InsertPublisherError, RemoveAccountStoreError, RequestOutcome, RotateOutcome, SaveInviteError,
    SaveProfileError, StartSessionError, StoredRefreshToken, StoredVerification,
};
use crate::domain::access::ports::dto::publisher::PublisherDetail;
use crate::domain::access::values::{
    AccountStatus, InviteToken, PasswordHash, RefreshToken, ReviewStatus, Role, VerificationToken,
};
use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::shared::ids::{AccountId, NewsletterId};
use crate::domain::shared::values::email::EmailAddress;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::{audit, tokens};
use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// The unique index on `lower(accounts.email)`.
const ACCOUNTS_EMAIL_KEY: &str = "accounts_email_key";

/// A PostgreSQL-backed implementation of the [`AccessDatastorePort`] trait.
///
/// Accounts live in `accounts`, their Password Credentials in `credentials`, Invites in
/// `invites`, Sessions in `sessions` and their Refresh Tokens in `refresh_tokens`. Invite and
/// Refresh Tokens are stored only as their SHA-256 digests ([`tokens::digest`]).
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

impl AccessDatastore {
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
        sqlx::query!(
            r#"INSERT INTO invites (id, account_id, token_hash, invited_by, expires_at)
            VALUES ($1, $2, $3, $4, $5)"#,
            InviteId::new().as_uuid(),
            account.id().as_uuid(),
            tokens::digest(token.as_ref()),
            invited_by.as_uuid(),
            expires_at,
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to store an invite of account {}",
                account.id().as_uuid()
            )
        })?;

        tx.commit().await.context("failed to commit the invite")?;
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
        // Task 6 unpublishes a Publisher's Published Newsletters here; until it adds the
        // Publisher tables no Publisher Account can be stored.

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

    async fn insert_publisher(
        &self,
        _account: &Account,
        _hash: &PasswordHash,
        _profile: &PublisherProfile,
        _token: &VerificationToken,
        _expires_at: DateTime<Utc>,
        _event: &AuditEvent,
    ) -> Result<(), InsertPublisherError> {
        Err(anyhow!("implemented in Task 6").into())
    }

    async fn find_verification(
        &self,
        _token: &VerificationToken,
    ) -> Result<Option<StoredVerification>, anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn consume_verification(
        &self,
        _account: &Account,
        _event: &AuditEvent,
    ) -> Result<(), ConsumeVerificationError> {
        Err(anyhow!("implemented in Task 6").into())
    }

    async fn record_verification_request(
        &self,
        _email: &EmailAddress,
        _now: DateTime<Utc>,
        _period_start: DateTime<Utc>,
        _max: usize,
    ) -> Result<RequestOutcome, anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn replace_verification_token(
        &self,
        _id: &AccountId,
        _token: &VerificationToken,
        _expires_at: DateTime<Utc>,
        _event: &AuditEvent,
    ) -> Result<(), anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn find_publisher_profile(
        &self,
        _id: &AccountId,
    ) -> Result<Option<PublisherProfile>, anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn find_publisher_detail(
        &self,
        _id: &AccountId,
    ) -> Result<Option<PublisherDetail>, anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn list_review_queue(&self, _page: Page) -> Result<Vec<PublisherProfile>, anyhow::Error> {
        Err(anyhow!("implemented in Task 6"))
    }

    async fn save_profile(
        &self,
        _profile: &PublisherProfile,
        _event: &AuditEvent,
        _expected_status: ReviewStatus,
    ) -> Result<(), SaveProfileError> {
        Err(anyhow!("implemented in Task 6").into())
    }

    async fn suspend_publisher(
        &self,
        _profile: &PublisherProfile,
        _event: &AuditEvent,
        _expected_status: ReviewStatus,
    ) -> Result<Vec<NewsletterId>, SaveProfileError> {
        Err(anyhow!("implemented in Task 6").into())
    }
}

fn is_unique_violation_of(err: &sqlx::Error, constraint: &str) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db_err)
            if db_err.is_unique_violation() && db_err.constraint() == Some(constraint)
    )
}
