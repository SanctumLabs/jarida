use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;
use uuid::Uuid;

use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// A message that ended Dead, as the people who run the service see it. It never holds the
/// payload, an address or a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMessage {
    pub id: OutboxMessageId,
    /// Recording order; the cursor of a listing.
    pub seq: i64,
    pub kind: OutboxKind,
    /// The Subscription, Invite or Account it is about.
    pub subject_id: Uuid,
    /// The Issue, for an Issue Email.
    pub issue_id: Option<Uuid>,
    pub attempts: u32,
    /// Why it ended Dead.
    pub reason: Option<String>,
    /// Its latest failed attempt, when that is not why it ended.
    pub last_error: Option<String>,
    pub recorded_at: DateTime<Utc>,
    pub died_at: Option<DateTime<Utc>>,
    /// Whether a re-drive now cannot send a second copy (see [`RedriveWindows`]).
    pub duplicate_safe: bool,
}

/// Which Dead messages: every one of a kind, or of one Issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadFilter {
    kind: Option<OutboxKind>,
    issue_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DeadFilterError {
    #[error("issue_id is only for the kind newsletter_issue")]
    IssueOfAnotherKind,
}

impl DeadFilter {
    /// An `issue_id` alone means that Issue's emails.
    pub fn new(kind: Option<OutboxKind>, issue_id: Option<Uuid>) -> Result<Self, DeadFilterError> {
        match (kind, issue_id) {
            (Some(kind), Some(_)) if kind != OutboxKind::NewsletterIssue => {
                Err(DeadFilterError::IssueOfAnotherKind)
            }
            (_, Some(_)) => Ok(Self {
                kind: Some(OutboxKind::NewsletterIssue),
                issue_id,
            }),
            (kind, None) => Ok(Self { kind, issue_id }),
        }
    }

    pub fn kind(&self) -> Option<OutboxKind> {
        self.kind
    }

    pub fn issue_id(&self) -> Option<Uuid> {
        self.issue_id
    }
}

/// How many messages one re-drive may name.
pub const MAX_REDRIVE_IDS: usize = 100;

/// Which Dead messages to re-drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedriveTarget(Target);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Messages(Vec<OutboxMessageId>),
    Matching(DeadFilter),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RedriveTargetError {
    #[error("name between 1 and {MAX_REDRIVE_IDS} messages")]
    WrongNumberOfMessages,
    #[error("a re-drive needs ids, a kind or an issue_id")]
    Everything,
}

impl RedriveTarget {
    pub fn messages(ids: Vec<OutboxMessageId>) -> Result<Self, RedriveTargetError> {
        if ids.is_empty() || ids.len() > MAX_REDRIVE_IDS {
            return Err(RedriveTargetError::WrongNumberOfMessages);
        }
        Ok(Self(Target::Messages(ids)))
    }

    /// Refuses a filter that filters nothing: re-driving every Dead message is never one decision.
    pub fn matching(filter: DeadFilter) -> Result<Self, RedriveTargetError> {
        if filter.kind.is_none() {
            return Err(RedriveTargetError::Everything);
        }
        Ok(Self(Target::Matching(filter)))
    }

    /// The messages it names, when it names them.
    pub fn ids(&self) -> Option<&[OutboxMessageId]> {
        match &self.0 {
            Target::Messages(ids) => Some(ids),
            Target::Matching(_) => None,
        }
    }

    /// The filter, when it is one.
    pub fn filter(&self) -> Option<&DeadFilter> {
        match &self.0 {
            Target::Messages(_) => None,
            Target::Matching(filter) => Some(filter),
        }
    }
}

/// How old a Dead message may be, counted from when it was recorded, for a re-drive to be unable
/// to send a second copy.
///
/// A message can be Dead though the email service accepted it: its last attempts may have timed
/// out after being accepted. While the service remembers the message's Idempotency-Key a repeat
/// is not a second email, so a re-drive is safe if every attempt it may make ends before then.
/// Past that, only a person can weigh a possible duplicate against a possible gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedriveWindows {
    /// For every kind but Issue Emails.
    pub transactional: TimeDelta,
    /// For Issue Emails, whose lane has its own schedule.
    pub bulk: TimeDelta,
}

/// What a re-drive did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Redriven {
    /// Messages that are pending again.
    pub redriven: u64,
    /// Messages left Dead because a second copy might be sent.
    pub held_back: u64,
    /// Whether messages it could have re-driven are left, because one call takes only so many.
    pub more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_means_its_issue_emails_and_no_other_kind() {
        let issue = Uuid::new_v4();
        assert_eq!(
            DeadFilter::new(None, Some(issue)).unwrap().kind(),
            Some(OutboxKind::NewsletterIssue)
        );
        assert_eq!(
            DeadFilter::new(Some(OutboxKind::AdminInvite), Some(issue)),
            Err(DeadFilterError::IssueOfAnotherKind)
        );
    }

    #[test]
    fn a_re_drive_of_everything_is_refused() {
        let everything = DeadFilter::new(None, None).unwrap();
        assert_eq!(
            RedriveTarget::matching(everything),
            Err(RedriveTargetError::Everything)
        );
    }

    #[test]
    fn a_re_drive_names_between_1_and_100_messages() {
        let ids = |n| (0..n).map(|_| OutboxMessageId::new()).collect::<Vec<_>>();
        assert!(RedriveTarget::messages(ids(0)).is_err());
        assert!(RedriveTarget::messages(ids(1)).is_ok());
        assert!(RedriveTarget::messages(ids(100)).is_ok());
        assert!(RedriveTarget::messages(ids(101)).is_err());
    }
}
