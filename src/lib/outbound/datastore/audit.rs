use crate::domain::audit::{Actor, AuditEvent};
use anyhow::Context;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// Stores `event` in `tx` and tags `tx` with its Actor (`jarida.actor`, for the rest of the
/// transaction), so the Change Records of the transaction's writes name the Actor and match the
/// event by transaction id.
///
/// The Change Record triggers read `jarida.actor` as each row is written, so call this before
/// the writes the event describes. The event's `transaction_id` is left to the column default:
/// the runtime role has no INSERT privilege on it.
#[tracing::instrument(
    name = "Record an audit event in the database",
    skip_all,
    fields(action = event.action().as_str())
)]
pub(crate) async fn record(
    tx: &mut Transaction<'_, Postgres>,
    event: &AuditEvent,
) -> anyhow::Result<()> {
    let actor = event.actor();
    tag(tx, actor).await?;

    let details =
        serde_json::to_string(event.details()).context("failed to encode audit event details")?;

    sqlx::query!(
        r#"INSERT INTO audit_events
            (id, occurred_at, actor_kind, actor_account_id, actor_subscriber_id, actor_detail,
             action, resource_type, resource_id, details)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::text::jsonb)"#,
        Uuid::new_v4(),
        event.occurred_at(),
        actor.kind(),
        actor.account_id().map(|id| id.as_uuid()),
        actor.subscriber_id().map(|id| id.as_uuid()),
        actor.os_user(),
        event.action().as_str(),
        event.resource().kind(),
        event.resource().id(),
        details,
    )
    .execute(&mut **tx)
    .await
    .with_context(|| format!("failed to store audit event {}", event.action().as_str()))?;

    Ok(())
}

/// Tags `tx` with `actor` (`jarida.actor`, for the rest of the transaction), so the Change
/// Records of its writes name the Actor. [record] does this itself; call it on its own only for
/// writes that must come before their event, such as storing the Account that is the event's
/// Actor.
pub(crate) async fn tag(tx: &mut Transaction<'_, Postgres>, actor: &Actor) -> anyhow::Result<()> {
    sqlx::query_scalar!(
        r#"SELECT set_config('jarida.actor', $1, true)"#,
        actor.as_setting(),
    )
    .fetch_one(&mut **tx)
    .await
    .context("failed to tag the transaction with its actor")?;
    Ok(())
}
