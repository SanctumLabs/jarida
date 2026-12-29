//! Fan-outs of Sent Issues in Postgres (`issue_fanouts`). Each chunk is one transaction: it locks
//! the fan-out and its Issue, records the chunk's Issue Emails in the outbox, and moves the cursor.
//! `issue_fanouts` is unaudited delivery plumbing; the one audited write, the Issue becoming Sent,
//! carries its own Audit Event.

use std::time::Duration;

use anyhow::Context;
use uuid::Uuid;

use crate::domain::newsletter::entities::id::{IssueId, NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::issue::{Issue, WrongIssueStatus};
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::issue_fanout::{
    ChunkOutcome, FanoutClaim, FanoutEvents, IssueFanoutPort,
};
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::audit;
use crate::outbound::datastore::issue_datastore::IssueDatastore;

#[derive(Debug, Clone)]
pub struct IssueFanoutDatastore<C> {
    client: PostgresClient,
    codec: C,
}

impl<C: NewsletterOutboxCodecPort> IssueFanoutDatastore<C> {
    pub fn new(client: PostgresClient, codec: C) -> Self {
        Self { client, codec }
    }

    /// Applies the entity's own transition `change` to the Issue as stored in `tx` (which the
    /// chunk holds locked), and stores the result through the Issue datastore's version-fenced
    /// write, so the rule stays the domain's and the write lands in this transaction.
    async fn transition(
        tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        id: &IssueId,
        change: impl FnOnce(&mut Issue) -> Result<(), WrongIssueStatus>,
    ) -> Result<(), anyhow::Error> {
        let read = IssueDatastore::find_in(tx, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("issue {} vanished mid-fan-out", id.as_uuid()))?;
        let mut issue = read.clone();
        change(&mut issue)
            .map_err(|e| anyhow::anyhow!("issue {} cannot leave {}", id.as_uuid(), e.0.as_str()))?;
        IssueDatastore::write(tx, &issue, &read)
            .await
            .map_err(|e| anyhow::anyhow!("failed to store issue {}: {e}", id.as_uuid()))
    }

    /// Ends the fan-out of `issue_id`: nothing is left to claim.
    async fn finish(
        tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        issue_id: Uuid,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"UPDATE issue_fanouts
            SET finished_at = now(), claim_id = NULL, locked_until = NULL
            WHERE issue_id = $1"#,
            issue_id,
        )
        .execute(&mut **tx)
        .await
        .with_context(|| format!("failed to end the fan-out of issue {issue_id}"))?;
        Ok(())
    }
}

/// The dedupe key of the Issue Email of `issue` to `subscription`: a chunk replayed after a crash
/// or a lost lease records nothing twice.
fn dedupe_key(issue: &IssueId, subscription: &Uuid) -> String {
    format!("issue:{}:{subscription}", issue.as_uuid())
}

impl<C: NewsletterOutboxCodecPort> IssueFanoutPort for IssueFanoutDatastore<C> {
    #[tracing::instrument(name = "Claim an issue fan-out", skip_all)]
    async fn claim(&self, lease: Duration) -> Result<Option<FanoutClaim>, anyhow::Error> {
        let claim_id = Uuid::new_v4();
        let claimed = sqlx::query!(
            r#"UPDATE issue_fanouts
            SET claim_id = $1, locked_until = now() + make_interval(secs => $2::float8)
            WHERE issue_id = (
                SELECT issue_id FROM issue_fanouts
                WHERE finished_at IS NULL
                  AND (locked_until IS NULL OR locked_until <= now())
                ORDER BY created_at
                LIMIT 1
                FOR UPDATE SKIP LOCKED
            )
            RETURNING issue_id, newsletter_id"#,
            claim_id,
            lease.as_secs_f64(),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to claim an issue fan-out")?;
        Ok(claimed.map(|row| FanoutClaim {
            issue_id: IssueId::from(row.issue_id),
            newsletter_id: NewsletterId::from(row.newsletter_id),
            claim_id,
        }))
    }

    #[tracing::instrument(
        name = "Record a chunk of an issue fan-out",
        skip_all,
        fields(issue_id = %claim.issue_id.as_uuid())
    )]
    async fn record_chunk(
        &self,
        claim: &FanoutClaim,
        chunk_size: u32,
        lease: Duration,
        events: &FanoutEvents,
    ) -> Result<ChunkOutcome, anyhow::Error> {
        let issue_id = claim.issue_id.as_uuid();
        let mut tx = self.client.begin_transaction().await?;
        // Locks the fan-out against another worker, the Issue against a Cancel, and the
        // Newsletter against an Unpublish (which waits for this chunk), until commit.
        let Some(fanout) = sqlx::query!(
            r#"SELECT f.cursor_id, f.sent_at, f.newsletter_id, i.status,
                n.status AS newsletter_status
            FROM issue_fanouts f
            JOIN issues i ON i.id = f.issue_id
            JOIN newsletters n ON n.id = f.newsletter_id
            WHERE f.issue_id = $1 AND f.claim_id = $2 AND f.finished_at IS NULL
            FOR UPDATE OF f
            FOR NO KEY UPDATE OF i
            FOR SHARE OF n"#,
            issue_id,
            claim.claim_id,
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock the fan-out of issue {issue_id}"))?
        else {
            return Ok(ChunkOutcome::Lost);
        };

        if fanout.status != "sending" {
            Self::finish(&mut tx, issue_id).await?;
            tx.commit()
                .await
                .context("failed to commit a stopped fan-out")?;
            return Ok(ChunkOutcome::Stopped);
        }

        if fanout.newsletter_status != "published" {
            // Nobody may receive it now; Cancel it rather than let it read Sent.
            audit::record(&mut tx, &events.withdrawn).await?;
            Self::transition(&mut tx, &claim.issue_id, |issue| {
                issue.withdraw(events.withdrawn.occurred_at())
            })
            .await?;
            Self::finish(&mut tx, issue_id).await?;
            tx.commit()
                .await
                .context("failed to commit a withdrawn fan-out")?;
            return Ok(ChunkOutcome::Withdrawn);
        }

        // The Audience: Confirmed now, and Confirmed at or before the Send.
        let audience = sqlx::query_scalar!(
            r#"SELECT id FROM subscriptions
            WHERE newsletter_id = $1 AND status = 'confirmed' AND confirmed_at <= $2
              AND ($3::uuid IS NULL OR id > $3)
            ORDER BY id
            LIMIT $4"#,
            fanout.newsletter_id,
            fanout.sent_at,
            fanout.cursor_id,
            i64::from(chunk_size),
        )
        .fetch_all(&mut *tx)
        .await
        .with_context(|| format!("failed to read the audience of issue {issue_id}"))?;

        let mut ids = Vec::with_capacity(audience.len());
        let mut payloads = Vec::with_capacity(audience.len());
        let mut versions = Vec::with_capacity(audience.len());
        let mut keys = Vec::with_capacity(audience.len());
        for subscription in &audience {
            let encoded = self.codec.encode(&NewsletterOutbox::IssueEmail {
                issue_id: claim.issue_id,
                subscription_id: SubscriptionId::from(*subscription),
            });
            ids.push(OutboxMessageId::new().as_uuid());
            payloads.push(encoded.json);
            versions.push(encoded.version);
            keys.push(dedupe_key(&claim.issue_id, subscription));
        }
        let kind = OutboxKind::NewsletterIssue;
        let recorded = sqlx::query!(
            r#"INSERT INTO outbox_messages
                (id, kind, payload, payload_version, subject_id, priority, dedupe_key)
            SELECT u.id, $1, u.payload::jsonb, u.version, u.subject_id, $2, u.dedupe_key
            FROM UNNEST($3::uuid[], $4::text[], $5::int2[], $6::uuid[], $7::text[])
                AS u(id, payload, version, subject_id, dedupe_key)
            ON CONFLICT (dedupe_key) WHERE dedupe_key IS NOT NULL DO NOTHING"#,
            kind.as_str(),
            kind.priority(),
            &ids,
            &payloads,
            &versions,
            &audience,
            &keys,
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to record issue emails of issue {issue_id}"))?
        .rows_affected();

        sqlx::query!(
            r#"UPDATE issue_fanouts
            SET cursor_id = coalesce($2, cursor_id),
                audience_count = audience_count + $3,
                locked_until = now() + make_interval(secs => $4::float8)
            WHERE issue_id = $1"#,
            issue_id,
            audience.last().copied(),
            i64::try_from(recorded).context("a chunk exceeds bigint")?,
            lease.as_secs_f64(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to move the fan-out of issue {issue_id}"))?;

        if audience.len() == chunk_size as usize {
            tx.commit()
                .await
                .context("failed to commit a fan-out chunk")?;
            return Ok(ChunkOutcome::More);
        }

        // The last chunk: the Issue is Sent. The event tags the transaction first, so the
        // Change Record of the Issue names the fan-out as its Actor.
        audit::record(&mut tx, &events.finished).await?;
        Self::transition(&mut tx, &claim.issue_id, Issue::finish_sending).await?;
        Self::finish(&mut tx, issue_id).await?;
        tx.commit()
            .await
            .context("failed to commit the last fan-out chunk")?;
        Ok(ChunkOutcome::Finished)
    }
}
