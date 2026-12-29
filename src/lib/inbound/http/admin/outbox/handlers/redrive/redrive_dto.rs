use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::outbox::values::redrive::{RedriveTarget, Redriven};
use crate::inbound::http::admin::outbox::handlers::dead_filter_dto::{
    ParseDeadMessagesHttpRequestError, parse_filter, parse_id,
};
use serde::{Deserialize, Serialize};

/// Which Dead messages to re-drive: `{"ids": [...]}`, or `{"kind": ..., "issue_id": ...}`, with
/// `accept_duplicates` beside either.
///
/// An unknown field is refused: a misspelt `issue_id` beside a `kind` would otherwise re-drive
/// every Issue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedriveRequestDto {
    ids: Option<Vec<String>>,
    kind: Option<String>,
    issue_id: Option<String>,
    #[serde(default)]
    accept_duplicates: bool,
}

impl RedriveRequestDto {
    /// What to re-drive, and whether a second copy is acceptable.
    pub fn try_into_domain(
        &self,
    ) -> Result<(RedriveTarget, bool), ParseDeadMessagesHttpRequestError> {
        let target = match &self.ids {
            Some(_) if self.kind.is_some() || self.issue_id.is_some() => {
                return Err(ParseDeadMessagesHttpRequestError::IdsAndFilter);
            }
            Some(ids) => RedriveTarget::messages(
                ids.iter()
                    .map(|raw| parse_id(raw).map(OutboxMessageId::from))
                    .collect::<Result<_, _>>()?,
            )?,
            None => RedriveTarget::matching(parse_filter(
                self.kind.as_deref(),
                self.issue_id.as_deref(),
            )?)?,
        };
        Ok((target, self.accept_duplicates))
    }
}

/// What a re-drive did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RedriveResponseDto {
    /// Messages that will be sent again.
    redriven: u64,
    /// Messages left Dead because a second copy might be sent.
    held_back: u64,
    /// Whether to call again: one call takes only so many.
    more: bool,
}

impl From<Redriven> for RedriveResponseDto {
    fn from(outcome: Redriven) -> Self {
        Self {
            redriven: outcome.redriven,
            held_back: outcome.held_back,
            more: outcome.more,
        }
    }
}
