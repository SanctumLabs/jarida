use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::issue_subject::IssueSubject;
use crate::domain::newsletter::values::rendition::RenditionTooLarge;
use thiserror::Error;

/// What writing a new Issue needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateIssue {
    pub subject: IssueSubject,
    pub body: IssueBody,
}

/// How far an Issue's emails have got. Once the Issue is Sent, the four ends add up to the
/// Audience.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeliveryCounts {
    /// Issue Emails recorded so far; the whole Audience once the Issue is Sent.
    pub audience: u64,
    /// Not finished: waiting, in flight or due a retry.
    pub pending: u64,
    /// The email service accepted it. Not proof that it reached an inbox.
    pub delivered: u64,
    /// The rules said not to send it by the time it was due.
    pub discarded: u64,
    /// Given up on.
    pub dead: u64,
}

#[derive(Debug, Error)]
pub enum CreateIssueError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is deleted")]
    NewsletterDeleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum EditIssueError {
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// No such Newsletter, or no such Issue in it.
    #[error("no such issue")]
    NotFound,

    #[error("the newsletter is deleted")]
    NewsletterDeleted,

    /// Only a Draft can be edited or deleted.
    #[error("the issue is {0}; only a draft can be changed")]
    NotDraft(IssueStatus),

    /// The Issue was changed after the caller read the version they named. Nothing was
    /// written; the caller reads it again and decides.
    #[error("the issue was changed since version {expected}; it is now version {current}")]
    Stale { expected: u64, current: u64 },

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum SendIssueError {
    /// No such Newsletter, or no such Issue in it.
    #[error("no such issue")]
    NotFound,

    /// The caller's Review Status does not allow Publishing, so it does not allow Sending.
    #[error("your publisher profile does not allow sending")]
    Forbidden,

    /// Only the Newsletter's owning Account may Send its Issues; staff may write and Cancel.
    #[error("only the newsletter's owner may send its issues")]
    NotOwner,

    #[error("the newsletter is deleted")]
    NewsletterDeleted,

    #[error("the newsletter must be published to send an issue")]
    NewsletterNotPublished,

    #[error("the issue is {0}; only a draft can be sent")]
    NotDraft(IssueStatus),

    /// The Issue was changed after the caller read the version they named.
    #[error("the issue was changed since version {expected}; it is now version {current}")]
    Stale { expected: u64, current: u64 },

    /// Every Issue Email prints a Postal Address, and there is none to print.
    #[error("{0}")]
    MissingPostalAddress(&'static str),

    /// The rendered HTML is over the size mailbox providers clip.
    #[error(transparent)]
    TooLarge(#[from] RenditionTooLarge),

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum CancelIssueError {
    /// No such Newsletter, or no such Issue in it.
    #[error("no such issue")]
    NotFound,

    #[error("your publisher profile does not allow changes")]
    Forbidden,

    #[error("the newsletter is deleted")]
    NewsletterDeleted,

    /// Only an Issue that is Sending or Sent can be Cancelled.
    #[error("the issue is {0}; only a sending or sent issue can be cancelled")]
    NotSent(IssueStatus),

    /// The Issue is Sent and none of its Issue Emails is pending, so there is nothing to stop.
    #[error("the issue is sent and none of its emails are still waiting to go out")]
    NothingPending,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum GetIssueError {
    #[error("no such issue")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}
