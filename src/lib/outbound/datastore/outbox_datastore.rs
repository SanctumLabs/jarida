use anyhow::{Context, anyhow};
use chrono::TimeDelta;
use uuid::Uuid;

use crate::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
use crate::domain::outbox::ports::outbox_stats::OutboxStatsPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::enums::Completion;
use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::outbox::values::outbox_stats::{LaneStats, OutboxStats};
use crate::infra::database::postgres_client::PostgresClient;

/// A PostgreSQL-backed implementation of the [`OutboxDatastorePort`] trait, over `outbox_messages`.
///
/// No transaction stays open while a message is sent: a claim is one statement that leases the
/// rows, and a completion is one statement fenced by the claim id.
#[derive(Debug, Clone)]
pub struct OutboxDatastore {
    client: PostgresClient,
}

/// The most rows [`OutboxDatastore::forget_finished`] deletes in one statement, so a large backlog
/// is deleted in short statements rather than one long one.
const FORGET_BATCH: i64 = 1000;

impl OutboxDatastore {
    pub fn new(client: PostgresClient) -> Self {
        Self { client }
    }

    /// Deletes the Delivered and Discarded messages finished more than `settled_for` ago (Issue
    /// Emails: `issues_settled_for`), and the Dead ones finished more than `dead_for` ago, by the
    /// database clock. Returns how many it deleted. Pending messages are never deleted.
    ///
    /// Issue Emails get their own, shorter retention because a blast adds a row per Subscriber,
    /// and they hold only ids. Idempotency doesn't depend on the row: the email service keeps
    /// the key.
    ///
    /// This is housekeeping with no domain rule in it, so it is not on the port.
    #[tracing::instrument(name = "Forget finished outbox messages", skip_all)]
    pub async fn forget_finished(
        &self,
        settled_for: TimeDelta,
        issues_settled_for: TimeDelta,
        dead_for: TimeDelta,
    ) -> Result<u64, anyhow::Error> {
        let settled_secs = settled_for.num_seconds() as f64;
        let issues_settled_secs = issues_settled_for.num_seconds() as f64;
        let dead_secs = dead_for.num_seconds() as f64;
        let mut forgotten = 0;
        loop {
            let deleted = sqlx::query!(
                r#"
                DELETE FROM outbox_messages
                WHERE id IN (
                    SELECT id FROM outbox_messages
                    WHERE (status IN ('delivered', 'discarded')
                           AND kind <> 'newsletter_issue'
                           AND completed_at < now() - make_interval(secs => $1::float8))
                       OR (status IN ('delivered', 'discarded')
                           AND kind = 'newsletter_issue'
                           AND completed_at < now() - make_interval(secs => $4::float8))
                       OR (status = 'dead'
                           AND completed_at < now() - make_interval(secs => $2::float8))
                    LIMIT $3
                )
                "#,
                settled_secs,
                dead_secs,
                FORGET_BATCH,
                issues_settled_secs,
            )
            .execute(self.client.pool())
            .await
            .context("failed to delete finished outbox messages")?
            .rows_affected();
            forgotten += deleted;
            if deleted < FORGET_BATCH as u64 {
                return Ok(forgotten);
            }
        }
    }
}

impl OutboxStatsPort for OutboxDatastore {
    /// Each branch of the union reads its own partial index, so the finished messages a large Send
    /// leaves behind cost nothing here.
    #[tracing::instrument(name = "Read the outbox figures", skip_all)]
    async fn stats(&self) -> Result<OutboxStats, anyhow::Error> {
        let rows = sqlx::query!(
            r#"
            SELECT bulk AS "bulk!",
                count(*) FILTER (WHERE pending) AS "pending!",
                count(*) FILTER (WHERE pending AND attempts > 0 AND last_error IS NOT NULL)
                    AS "retrying!",
                coalesce(extract(epoch FROM max(now() - greatest(available_at, locked_until))
                    FILTER (WHERE pending AND available_at <= now()
                        AND (locked_until IS NULL OR locked_until <= now()))), 0)::bigint
                    AS "oldest_due_seconds!",
                coalesce(extract(epoch FROM max(now() - created_at)
                    FILTER (WHERE pending)), 0)::bigint AS "oldest_pending_seconds!",
                count(*) FILTER (WHERE NOT pending) AS "dead!",
                count(*) FILTER (WHERE NOT pending AND completed_at > now() - interval '1 hour')
                    AS "dead_last_hour!"
            FROM (
                SELECT kind = 'newsletter_issue' AS bulk, true AS pending, attempts, last_error,
                    available_at, locked_until, created_at, completed_at
                FROM outbox_messages WHERE status = 'pending'
                UNION ALL
                SELECT kind = 'newsletter_issue', false, attempts, last_error,
                    available_at, locked_until, created_at, completed_at
                FROM outbox_messages WHERE status = 'dead'
            ) AS messages
            GROUP BY bulk
            "#
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to read the outbox figures")?;

        let count = |n: i64| u64::try_from(n).unwrap_or(0);
        let mut stats = OutboxStats::default();
        for row in rows {
            let lane = LaneStats {
                pending: count(row.pending),
                retrying: count(row.retrying),
                oldest_due: TimeDelta::seconds(row.oldest_due_seconds),
                oldest_pending: TimeDelta::seconds(row.oldest_pending_seconds),
                dead: count(row.dead),
                dead_last_hour: count(row.dead_last_hour),
            };
            if row.bulk {
                stats.bulk = lane;
            } else {
                stats.transactional = lane;
            }
        }
        Ok(stats)
    }
}

/// Records a message owed, on the caller's connection, so it commits or rolls back with the
/// change that caused it. Every context datastore calls this inside its own transaction.
///
/// `pub` rather than `pub(crate)` only so the integration tests can arrange rows with it.
#[tracing::instrument(
    name = "Record an outbox message in the database",
    skip_all,
    fields(outbox_message_id = %id.as_uuid(), kind = kind.as_str())
)]
pub async fn insert_outbox_message(
    conn: &mut sqlx::PgConnection,
    id: &OutboxMessageId,
    kind: OutboxKind,
    subject_id: Uuid,
    payload: &EncodedPayload,
) -> Result<(), anyhow::Error> {
    sqlx::query!(
        r#"
        INSERT INTO outbox_messages (id, kind, payload, payload_version, subject_id, priority)
        VALUES ($1, $2, $3::text::jsonb, $4, $5, $6)
        "#,
        id.as_uuid(),
        kind.as_str(),
        payload.json,
        payload.version,
        subject_id,
        kind.priority(),
    )
    .execute(conn)
    .await
    .with_context(|| format!("failed to record outbox message {}", id.as_uuid()))?;
    Ok(())
}

impl OutboxDatastorePort for OutboxDatastore {
    #[tracing::instrument(name = "Claim due outbox messages", skip_all, fields(batch = batch, kinds = kinds.len()))]
    async fn claim_due(
        &self,
        batch: u32,
        lease: TimeDelta,
        kinds: &[OutboxKind],
    ) -> Result<Vec<ClaimedMessage>, anyhow::Error> {
        let claim_id = ClaimId::new();
        let kinds: Vec<String> = kinds.iter().map(|k| k.as_str().to_string()).collect();
        let lease_ms = lease.num_milliseconds() as f64;

        let rows = sqlx::query!(
            r#"
            UPDATE outbox_messages
            SET claim_id = $1,
                locked_until = now() + make_interval(secs => $2::float8 / 1000.0),
                attempts = attempts + 1
            WHERE id IN (
                SELECT id FROM outbox_messages
                WHERE status = 'pending'
                  AND available_at <= now()
                  AND (locked_until IS NULL OR locked_until <= now())
                  AND kind = ANY($3)
                ORDER BY priority, available_at
                LIMIT $4
                FOR UPDATE SKIP LOCKED
            )
            RETURNING id, seq, kind, subject_id, attempts, payload_version,
                      payload::text AS "payload!"
            "#,
            claim_id.as_uuid(),
            lease_ms,
            &kinds,
            i64::from(batch),
        )
        .fetch_all(self.client.pool())
        .await
        .context("failed to claim outbox messages")?;

        rows.into_iter()
            .map(|row| {
                let kind = OutboxKind::parse(&row.kind)
                    .ok_or_else(|| anyhow!("outbox message {} has unknown kind", row.id))?;
                Ok(ClaimedMessage {
                    id: row.id.into(),
                    claim_id,
                    seq: row.seq,
                    kind,
                    subject_id: row.subject_id,
                    attempts: u32::try_from(row.attempts).with_context(|| {
                        format!("outbox message {} has a negative attempt count", row.id)
                    })?,
                    payload: EncodedPayload {
                        version: row.payload_version,
                        json: row.payload,
                    },
                })
            })
            .collect()
    }

    #[tracing::instrument(
        name = "Complete an outbox message",
        skip_all,
        fields(outbox_message_id = %id.as_uuid())
    )]
    async fn complete(
        &self,
        id: &OutboxMessageId,
        claim: &ClaimId,
        completion: &Completion,
    ) -> Result<(), CompleteError> {
        let result = match completion {
            Completion::Delivered => {
                sqlx::query!(
                    r#"
                    UPDATE outbox_messages
                    SET status = 'delivered', completed_at = now(),
                        claim_id = NULL, locked_until = NULL
                    WHERE id = $1 AND claim_id = $2
                    "#,
                    id.as_uuid(),
                    claim.as_uuid(),
                )
                .execute(self.client.pool())
                .await
            }
            Completion::Discarded(reason) => finish(self, id, claim, "discarded", reason).await,
            Completion::Dead(reason) => finish(self, id, claim, "dead", reason).await,
            Completion::RetryIn { delay, error } => {
                let delay_ms = delay.num_milliseconds() as f64;
                sqlx::query!(
                    r#"
                    UPDATE outbox_messages
                    SET available_at = now() + make_interval(secs => $3::float8 / 1000.0),
                        last_error = $4, claim_id = NULL, locked_until = NULL
                    WHERE id = $1 AND claim_id = $2
                    "#,
                    id.as_uuid(),
                    claim.as_uuid(),
                    delay_ms,
                    error,
                )
                .execute(self.client.pool())
                .await
            }
            Completion::Throttled {
                delay,
                error,
                refund_window,
            } => {
                let delay_ms = delay.num_milliseconds() as f64;
                let window_ms = refund_window.num_milliseconds() as f64;
                sqlx::query!(
                    r#"
                    UPDATE outbox_messages
                    SET available_at = now() + make_interval(secs => $3::float8 / 1000.0),
                        attempts = CASE
                            WHEN created_at > now() - make_interval(secs => $5::float8 / 1000.0)
                            THEN greatest(attempts - 1, 0)
                            ELSE attempts
                        END,
                        last_error = $4, claim_id = NULL, locked_until = NULL
                    WHERE id = $1 AND claim_id = $2
                    "#,
                    id.as_uuid(),
                    claim.as_uuid(),
                    delay_ms,
                    error,
                    window_ms,
                )
                .execute(self.client.pool())
                .await
            }
        }
        .with_context(|| format!("failed to complete outbox message {}", id.as_uuid()))?;

        if result.rows_affected() == 0 {
            return Err(CompleteError::ClaimLost);
        }
        Ok(())
    }

    #[tracing::instrument(name = "Find a newer outbox message", skip_all, fields(%subject_id, after_seq = after_seq))]
    async fn find_newer(
        &self,
        subject_id: Uuid,
        kinds: &[OutboxKind],
        after_seq: i64,
    ) -> Result<Option<(OutboxKind, OutboxMessageId)>, anyhow::Error> {
        let kinds: Vec<String> = kinds.iter().map(|k| k.as_str().to_string()).collect();
        let row = sqlx::query!(
            r#"
            SELECT id, kind FROM outbox_messages
            WHERE subject_id = $1 AND kind = ANY($2) AND seq > $3
            ORDER BY seq DESC
            LIMIT 1
            "#,
            subject_id,
            &kinds,
            after_seq,
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look for a newer outbox message")?;

        row.map(|row| {
            let kind = OutboxKind::parse(&row.kind)
                .ok_or_else(|| anyhow!("outbox message {} has unknown kind", row.id))?;
            Ok((kind, row.id.into()))
        })
        .transpose()
    }
}

/// Ends a claimed row as `discarded` or `dead`, with its reason.
async fn finish(
    store: &OutboxDatastore,
    id: &OutboxMessageId,
    claim: &ClaimId,
    status: &str,
    reason: &str,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE outbox_messages
        SET status = $3, outcome_reason = $4, completed_at = now(),
            claim_id = NULL, locked_until = NULL
        WHERE id = $1 AND claim_id = $2
        "#,
        id.as_uuid(),
        claim.as_uuid(),
        status,
        reason,
    )
    .execute(store.client.pool())
    .await
}
