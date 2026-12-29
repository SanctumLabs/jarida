use crate::domain::outbox::values::redrive::{DeadFilter, DeadMessage};
use crate::inbound::http::admin::outbox::handlers::dead_filter_dto::{
    ParseDeadMessagesHttpRequestError, parse_filter,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const DEFAULT_LIMIT: u32 = 20;
const MAX_LIMIT: u32 = 100;

/// The query of a listing: `?kind=&issue_id=&before=&limit=`, all optional.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDeadRequestDto {
    kind: Option<String>,
    issue_id: Option<String>,
    /// The `seq` of the last message already seen.
    before: Option<i64>,
    limit: Option<u32>,
}

impl ListDeadRequestDto {
    pub fn try_into_domain(
        &self,
    ) -> Result<(DeadFilter, Option<i64>, u32), ParseDeadMessagesHttpRequestError> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(ParseDeadMessagesHttpRequestError::Limit(MAX_LIMIT));
        }
        let filter = parse_filter(self.kind.as_deref(), self.issue_id.as_deref())?;
        Ok((filter, self.before, limit))
    }
}

/// A Dead message as the admin API shows it. It never holds an address, a payload or a token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeadMessageResponseDto {
    id: String,
    /// Pass the last one listed as `before` for the next page.
    seq: i64,
    kind: &'static str,
    subject_id: String,
    issue_id: Option<String>,
    attempts: u32,
    reason: Option<String>,
    last_error: Option<String>,
    recorded_at: DateTime<Utc>,
    died_at: Option<DateTime<Utc>>,
    /// Whether a re-drive now cannot send a second copy.
    duplicate_safe: bool,
}

impl From<&DeadMessage> for DeadMessageResponseDto {
    fn from(message: &DeadMessage) -> Self {
        Self {
            id: message.id.as_uuid().to_string(),
            seq: message.seq,
            kind: message.kind.as_str(),
            subject_id: message.subject_id.to_string(),
            issue_id: message.issue_id.map(|id| id.to_string()),
            attempts: message.attempts,
            reason: message.reason.clone(),
            last_error: message.last_error.clone(),
            recorded_at: message.recorded_at,
            died_at: message.died_at,
            duplicate_safe: message.duplicate_safe,
        }
    }
}
