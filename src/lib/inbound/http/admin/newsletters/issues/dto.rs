use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
use crate::domain::newsletter::ports::dto::issue::{CreateIssue, DeliveryCounts};
use crate::domain::newsletter::ports::dto::newsletter::{Page, PageError};
use crate::domain::newsletter::values::issue_body::{IssueBody, IssueBodyError};
use crate::domain::newsletter::values::issue_subject::{IssueSubject, IssueSubjectError};
use crate::domain::newsletter::values::issue_version::{IssueVersion, IssueVersionError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const DEFAULT_PER_PAGE: u32 = 20;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseIssueHttpRequestError {
    #[error(transparent)]
    Subject(#[from] IssueSubjectError),

    #[error(transparent)]
    Body(#[from] IssueBodyError),

    #[error(transparent)]
    Page(#[from] PageError),

    #[error(transparent)]
    Version(#[from] IssueVersionError),
}

/// The body of an Issue to write: `{"subject": "...", "body": "<Markdown>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateIssueRequestDto {
    subject: String,
    body: String,
}

impl CreateIssueRequestDto {
    pub fn try_into_domain(&self) -> Result<CreateIssue, ParseIssueHttpRequestError> {
        Ok(CreateIssue {
            subject: IssueSubject::new(&self.subject)?,
            body: IssueBody::new(&self.body)?,
        })
    }
}

/// An edit to a Draft: `{"version": n, "subject": ..., "body": ...}`. `version` is required: it
/// is the version the client read, and the edit is refused with a `409` if the Issue has changed
/// since. A field left out is kept; neither can be cleared.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateIssueRequestDto {
    version: u64,
    subject: Option<String>,
    body: Option<String>,
}

impl UpdateIssueRequestDto {
    pub fn try_into_domain(
        &self,
    ) -> Result<(IssueVersion, IssueChanges), ParseIssueHttpRequestError> {
        Ok((
            IssueVersion::new(self.version)?,
            IssueChanges {
                subject: self.subject.as_deref().map(IssueSubject::new).transpose()?,
                body: self.body.as_deref().map(IssueBody::new).transpose()?,
            },
        ))
    }
}

/// A Send: `{"version": n}`, the version the client read. The Send is refused with a `409` if the
/// Issue has changed since, so what goes out is what the sender last saw.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SendIssueRequestDto {
    version: u64,
}

impl SendIssueRequestDto {
    pub fn try_into_domain(&self) -> Result<IssueVersion, ParseIssueHttpRequestError> {
        Ok(IssueVersion::new(self.version)?)
    }
}

/// The query of a list: `?page=&per_page=`, both optional.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ListIssuesRequestDto {
    page: Option<u32>,
    per_page: Option<u32>,
}

impl ListIssuesRequestDto {
    pub fn try_into_domain(&self) -> Result<Page, ParseIssueHttpRequestError> {
        Ok(Page::new(
            self.page.unwrap_or(1),
            self.per_page.unwrap_or(DEFAULT_PER_PAGE),
        )?)
    }
}

/// An Issue as the people who manage its Newsletter see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IssueResponseDto {
    id: String,
    newsletter_id: String,
    subject: String,
    /// The Markdown, as written.
    body: String,
    /// `draft`, `sending`, `sent` or `cancelled`.
    status: &'static str,
    created_at: DateTime<Utc>,
    created_by: String,
    sent_at: Option<DateTime<Utc>>,
    sent_by: Option<String>,
    cancelled_at: Option<DateTime<Utc>>,
    /// The Account that Cancelled it; `null` on a Cancelled Issue means the Newsletter stopped
    /// being Published while it was Sending.
    cancelled_by: Option<String>,
    audience_count: u64,
    /// Name it in an edit or a Send: either is refused if the Issue has changed since.
    version: u64,
}

impl From<&Issue> for IssueResponseDto {
    fn from(issue: &Issue) -> Self {
        Self {
            id: issue.id().as_uuid().to_string(),
            newsletter_id: issue.newsletter_id().as_uuid().to_string(),
            subject: issue.subject().as_ref().to_string(),
            body: issue.body().as_ref().to_string(),
            status: issue.status().as_str(),
            created_at: issue.created().at,
            created_by: issue.created().by.as_uuid().to_string(),
            sent_at: issue.sent().map(|s| s.at),
            sent_by: issue.sent().map(|s| s.by.as_uuid().to_string()),
            cancelled_at: issue.cancelled().map(|c| c.at),
            cancelled_by: issue
                .cancelled()
                .and_then(|c| c.by.map(|by| by.as_uuid().to_string())),
            audience_count: issue.audience_count(),
            version: issue.version().get(),
        }
    }
}

/// How far an Issue's emails have got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IssueDeliveryResponseDto {
    audience: u64,
    pending: u64,
    delivered: u64,
    discarded: u64,
    dead: u64,
}

impl From<DeliveryCounts> for IssueDeliveryResponseDto {
    fn from(delivery: DeliveryCounts) -> Self {
        Self {
            audience: delivery.audience,
            pending: delivery.pending,
            delivered: delivery.delivered,
            discarded: delivery.discarded,
            dead: delivery.dead,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CreateIssueRequestDto, UpdateIssueRequestDto};

    #[test]
    fn a_create_needs_a_valid_subject_and_body() {
        let parse = |json: &str| {
            serde_json::from_str::<CreateIssueRequestDto>(json)
                .unwrap()
                .try_into_domain()
        };
        assert!(parse(r#"{"subject": "Hi", "body": "Hello"}"#).is_ok());
        assert_eq!(
            parse(r#"{"subject": "a\nb", "body": "Hello"}"#)
                .unwrap_err()
                .to_string(),
            "subject must not contain control characters such as line breaks or tabs"
        );
        assert_eq!(
            parse(r#"{"subject": "Hi", "body": " "}"#)
                .unwrap_err()
                .to_string(),
            "body must not be empty"
        );
    }

    #[test]
    fn an_update_must_name_the_version_it_read() {
        assert!(serde_json::from_str::<UpdateIssueRequestDto>(r#"{"body": "New"}"#).is_err());
        assert!(
            serde_json::from_str::<UpdateIssueRequestDto>(r#"{"version": 0, "body": "New"}"#)
                .unwrap()
                .try_into_domain()
                .is_err()
        );
    }

    #[test]
    fn an_update_keeps_what_it_leaves_out() {
        let (version, changes) =
            serde_json::from_str::<UpdateIssueRequestDto>(r#"{"version": 3, "body": "New"}"#)
                .unwrap()
                .try_into_domain()
                .unwrap();
        assert_eq!(version.get(), 3);
        assert!(changes.subject.is_none());
        assert_eq!(changes.body.unwrap().as_ref(), "New");
    }
}
