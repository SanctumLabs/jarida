//! Issues in Postgres. Every write runs in one transaction with its Audit Event, and a
//! Publisher's write first re-checks their standing under the lock Newsletter writes take.

use anyhow::Context;
use sqlx::{Postgres, Transaction};

use crate::domain::access::ports::dto::authenticated_account::PublisherStanding;
use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::ports::issue_datastore::{IssueDatastorePort, SaveIssueError};
use crate::domain::newsletter::ports::newsletter_datastore::NewsletterDatastorePort;
use crate::domain::shared::ids::AccountId;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::audit;
use crate::outbound::datastore::models::issue_model::IssueRow;
use crate::outbound::datastore::newsletter_datastore::NewsletterDatastore;

/// An Issue's version as stored.
fn version(issue: &Issue) -> Result<i64, anyhow::Error> {
    i64::try_from(issue.version().get()).context("an issue version exceeds bigint")
}

#[derive(Debug, Clone)]
pub struct IssueDatastore {
    client: PostgresClient,
    newsletters: NewsletterDatastore,
}

impl IssueDatastore {
    pub fn new(client: PostgresClient) -> Self {
        Self {
            newsletters: NewsletterDatastore::new(client.clone()),
            client,
        }
    }

    /// Begins a transaction, re-checks `expected_standing` against `owner`'s Profile (locking
    /// it), checks that the Newsletter is not Deleted (locking it), and records `event`.
    async fn begin(
        &self,
        newsletter_id: &NewsletterId,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<Transaction<'static, Postgres>, SaveIssueError> {
        let mut tx = self.client.begin_transaction().await?;
        if let Some(expected) = expected_standing {
            let stored = NewsletterDatastore::publisher_standing_for_update(&mut tx, owner).await?;
            if stored != Some(expected.review_status) {
                return Err(SaveIssueError::StandingChanged);
            }
        }
        // FOR SHARE conflicts with the row lock a Newsletter Delete's UPDATE takes, so a Delete
        // either committed before this read or waits for this transaction. The Issue's foreign
        // key alone takes FOR KEY SHARE, which a status-only UPDATE does not wait for.
        let status = sqlx::query_scalar!(
            r#"SELECT status FROM newsletters WHERE id = $1 FOR SHARE"#,
            newsletter_id.as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock newsletter {}", newsletter_id.as_uuid()))?;
        match status.as_deref() {
            None | Some("deleted" | "purged") => return Err(SaveIssueError::NewsletterDeleted),
            Some(_) => {}
        }
        audit::record(&mut tx, event).await?;
        Ok(tx)
    }

    async fn commit(
        tx: Transaction<'static, Postgres>,
        issue: &Issue,
    ) -> Result<(), SaveIssueError> {
        tx.commit()
            .await
            .with_context(|| format!("failed to commit issue {}", issue.id().as_uuid()))?;
        Ok(())
    }
}

impl IssueDatastorePort for IssueDatastore {
    #[tracing::instrument(
        name = "Insert an issue in the database",
        skip_all,
        fields(issue_id = %issue.id().as_uuid())
    )]
    async fn insert(
        &self,
        issue: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<(), SaveIssueError> {
        let mut tx = self
            .begin(issue.newsletter_id(), owner, expected_standing, event)
            .await?;
        sqlx::query!(
            r#"INSERT INTO issues
                (id, newsletter_id, subject, body, status, created_at, created_by, version)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
            issue.id().as_uuid(),
            issue.newsletter_id().as_uuid(),
            issue.subject().as_ref(),
            issue.body().as_ref(),
            issue.status().as_str(),
            issue.created().at,
            issue.created().by.as_uuid(),
            version(issue)?,
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to insert issue {}", issue.id().as_uuid()))?;
        Self::commit(tx, issue).await
    }

    #[tracing::instrument(
        name = "Update an issue in the database",
        skip_all,
        fields(issue_id = %issue.id().as_uuid())
    )]
    async fn update(
        &self,
        issue: &Issue,
        read: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<(), SaveIssueError> {
        let mut tx = self
            .begin(issue.newsletter_id(), owner, expected_standing, event)
            .await?;
        let rendition = issue.rendition();
        let updated = sqlx::query!(
            r#"UPDATE issues SET
                subject = $3, body = $4, status = $5, sent_at = $6, sent_by = $7,
                cancelled_at = $8, cancelled_by = $9, rendered_html = $10, rendered_text = $11,
                version = $12, updated_at = now()
            WHERE id = $1 AND version = $2"#,
            issue.id().as_uuid(),
            version(read)?,
            issue.subject().as_ref(),
            issue.body().as_ref(),
            issue.status().as_str(),
            issue.sent().map(|s| s.at),
            issue.sent().map(|s| s.by.as_uuid()),
            issue.cancelled().map(|s| s.at),
            issue.cancelled().map(|s| s.by.as_uuid()),
            rendition.map(|r| r.html()),
            rendition.map(|r| r.text()),
            version(issue)?,
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to update issue {}", issue.id().as_uuid()))?
        .rows_affected();
        if updated == 0 {
            return Err(SaveIssueError::Changed);
        }
        Self::commit(tx, issue).await
    }

    #[tracing::instrument(
        name = "Delete an issue in the database",
        skip_all,
        fields(issue_id = %issue.id().as_uuid())
    )]
    async fn delete(
        &self,
        issue: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> Result<(), SaveIssueError> {
        let mut tx = self
            .begin(issue.newsletter_id(), owner, expected_standing, event)
            .await?;
        let deleted = sqlx::query!(
            r#"DELETE FROM issues WHERE id = $1 AND status = 'draft'"#,
            issue.id().as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to delete issue {}", issue.id().as_uuid()))?
        .rows_affected();
        if deleted == 0 {
            return Err(SaveIssueError::Changed);
        }
        Self::commit(tx, issue).await
    }

    async fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<Newsletter>, anyhow::Error> {
        self.newsletters.find(id).await
    }

    #[tracing::instrument(
        name = "Find an issue in the database",
        skip_all,
        fields(issue_id = %id.as_uuid())
    )]
    async fn find(
        &self,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<Option<Issue>, anyhow::Error> {
        sqlx::query_as!(
            IssueRow,
            r#"SELECT id, newsletter_id, subject, body, status, created_at, created_by, sent_at,
                sent_by, cancelled_at, cancelled_by, rendered_html, rendered_text, version
            FROM issues WHERE id = $1 AND newsletter_id = $2"#,
            id.as_uuid(),
            newsletter_id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up issue {}", id.as_uuid()))?
        .map(Issue::try_from)
        .transpose()
    }

    #[tracing::instrument(
        name = "List issues in the database",
        skip_all,
        fields(newsletter_id = %newsletter_id.as_uuid())
    )]
    async fn list(
        &self,
        newsletter_id: &NewsletterId,
        page: Page,
    ) -> Result<Vec<Issue>, anyhow::Error> {
        let offset = i64::try_from(page.offset()).context("page offset is too large")?;
        sqlx::query_as!(
            IssueRow,
            r#"SELECT id, newsletter_id, subject, body, status, created_at, created_by, sent_at,
                sent_by, cancelled_at, cancelled_by, rendered_html, rendered_text, version
            FROM issues WHERE newsletter_id = $1
            ORDER BY created_at DESC, id DESC
            LIMIT $2 OFFSET $3"#,
            newsletter_id.as_uuid(),
            i64::from(page.per_page()),
            offset,
        )
        .fetch_all(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to list the issues of newsletter {}",
                newsletter_id.as_uuid()
            )
        })?
        .into_iter()
        .map(Issue::try_from)
        .collect()
    }
}
