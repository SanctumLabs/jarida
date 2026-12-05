use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::issue_subject::IssueSubject;
use thiserror::Error;

/// What writing a new Issue needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateIssue {
    pub subject: IssueSubject,
    pub body: IssueBody,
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
