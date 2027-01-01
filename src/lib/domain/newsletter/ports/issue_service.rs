use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
use crate::domain::newsletter::ports::dto::issue::{
    CancelIssueError, CreateIssue, CreateIssueError, DeliveryCounts, EditIssueError, GetIssueError,
    SendIssueError,
};
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::values::issue_version::IssueVersion;

/// Writing a Newsletter's Issues, as consumed by inbound adapters.
///
/// The rules of [permission](crate::domain::newsletter::permission) apply as for Newsletters: a
/// Newsletter the caller may not manage is `NotFound`, and so is every Issue in it; a write the
/// caller may not make is `Forbidden`. Writes to a Deleted Newsletter's Issues are refused.
pub trait IssueServicePort: Send + Sync + Clone + 'static {
    /// Writes a new Draft Issue.
    fn create(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        req: CreateIssue,
    ) -> impl Future<Output = Result<Issue, CreateIssueError>> + Send;

    /// Changes a Draft's subject or body, only if it is still at `expected`, the version the
    /// caller read; otherwise [EditIssueError::Stale]. A request that changes nothing writes
    /// nothing.
    fn edit(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
        expected: IssueVersion,
        changes: IssueChanges,
    ) -> impl Future<Output = Result<Issue, EditIssueError>> + Send;

    /// Sends a Draft at `expected`, the version the caller read: renders it, freezes it and its
    /// footer Postal Address, and starts recording one Issue Email per Subscription Confirmed
    /// now. Only the Newsletter's owning Account may Send, while it may Publish, and only to a
    /// Published Newsletter.
    fn send(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
        expected: IssueVersion,
    ) -> impl Future<Output = Result<Issue, SendIssueError>> + Send;

    /// Cancels an Issue that is Sending, or Sent with Issue Emails still pending: those are
    /// discarded. What was delivered, or is on its way to the email service, cannot be recalled.
    /// With nothing pending a Sent Issue is refused as [CancelIssueError::NothingPending], so
    /// an Issue that reached its whole Audience never reads Cancelled for no effect.
    fn cancel(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<Issue, CancelIssueError>> + Send;

    /// Deletes a Draft.
    fn delete(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<(), EditIssueError>> + Send;

    /// One Issue, in any status.
    fn get(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<Issue, GetIssueError>> + Send;

    /// How far one Issue's emails have got: all zero for a Draft. For anyone who may manage the
    /// Newsletter.
    fn delivery(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<DeliveryCounts, GetIssueError>> + Send;

    /// One page of the Newsletter's Issues, newest first. `NotFound` is about the Newsletter.
    fn list(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        page: Page,
    ) -> impl Future<Output = Result<Vec<Issue>, GetIssueError>> + Send;
}
