/*!
An Issue: one piece of writing a Newsletter sends to its Subscribers.

An Issue is written as a Draft, and only a Draft can be edited or deleted. Send moves it to
Sending, freezing its Rendition; it becomes Sent once every Issue Email owed for it is recorded.
It becomes Cancelled if an Account stops it, while Sending or once Sent, or if the fan-out does
because the Newsletter stopped being Published mid-Send. Cancelled is final. Who may do each of
these, and whether a Sent Issue has anything left to stop, is decided by the service, not here.
*/

use crate::domain::access::values::PostalAddress;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::newsletter::Stamp;
use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::issue_subject::IssueSubject;
use crate::domain::newsletter::values::issue_version::IssueVersion;
use crate::domain::newsletter::values::rendition::Rendition;
use crate::domain::shared::ids::AccountId;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// When an Issue was Cancelled, and by whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cancellation {
    pub at: DateTime<Utc>,
    /// The Account that Cancelled it; `None` when the fan-out Cancelled it because its
    /// Newsletter stopped being Published (Unpublished, Deleted, or its Publisher Suspended)
    /// while it was Sending.
    pub by: Option<AccountId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    id: IssueId,
    newsletter_id: NewsletterId,
    subject: IssueSubject,
    body: IssueBody,
    status: IssueStatus,
    created: Stamp,
    /// The moment of Send, and who Sent it. Its time decides the Audience. Set from Sending on.
    sent: Option<Stamp>,
    /// Set exactly while Cancelled.
    cancelled: Option<Cancellation>,
    /// Set from Sending on.
    rendition: Option<Rendition>,
    /// The Postal Address printed in every Issue Email's footer, frozen at Send. Set from
    /// Sending on.
    postal_address: Option<PostalAddress>,
    /// How many Issue Emails have been recorded for it so far.
    audience_count: u64,
    /// Moves to the next version with every change below that changes anything.
    version: IssueVersion,
}

/// The Issue's status does not allow what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the issue is {0}, so it cannot do that")]
pub struct WrongIssueStatus(pub IssueStatus);

/// What [`Issue::edit`] changes. `None` keeps a field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueChanges {
    pub subject: Option<IssueSubject>,
    pub body: Option<IssueBody>,
}

impl Issue {
    /// What writing an Issue produces: a Draft with a new identity.
    pub fn draft(
        newsletter_id: NewsletterId,
        subject: IssueSubject,
        body: IssueBody,
        created: Stamp,
    ) -> Self {
        Self {
            id: IssueId::new(),
            newsletter_id,
            subject,
            body,
            status: IssueStatus::Draft,
            created,
            sent: None,
            cancelled: None,
            rendition: None,
            postal_address: None,
            audience_count: 0,
            version: IssueVersion::FIRST,
        }
    }

    /// An Issue that already exists, rebuilt from storage.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_from_storage(
        id: IssueId,
        newsletter_id: NewsletterId,
        subject: IssueSubject,
        body: IssueBody,
        status: IssueStatus,
        created: Stamp,
        sent: Option<Stamp>,
        cancelled: Option<Cancellation>,
        rendition: Option<Rendition>,
        postal_address: Option<PostalAddress>,
        audience_count: u64,
        version: IssueVersion,
    ) -> Self {
        Self {
            id,
            newsletter_id,
            subject,
            body,
            status,
            created,
            sent,
            cancelled,
            rendition,
            postal_address,
            audience_count,
            version,
        }
    }

    /// Changes a Draft's subject or body, and names the fields whose value changed.
    pub fn edit(&mut self, changes: IssueChanges) -> Result<Vec<&'static str>, WrongIssueStatus> {
        self.require(IssueStatus::Draft)?;
        let mut changed = Vec::new();
        if let Some(subject) = changes.subject
            && subject != self.subject
        {
            self.subject = subject;
            changed.push("subject");
        }
        if let Some(body) = changes.body
            && body != self.body
        {
            self.body = body;
            changed.push("body");
        }
        if !changed.is_empty() {
            self.version = self.version.next();
        }
        Ok(changed)
    }

    /// Only a Draft can be deleted: anything past it has, or had, emails owed.
    pub fn ensure_deletable(&self) -> Result<(), WrongIssueStatus> {
        self.require(IssueStatus::Draft)
    }

    /// Send: a Draft becomes Sending, with its Rendition and footer Postal Address frozen, and
    /// the moment that decides its Audience.
    pub fn begin_sending(
        &mut self,
        rendition: Rendition,
        postal_address: PostalAddress,
        sent: Stamp,
    ) -> Result<(), WrongIssueStatus> {
        self.require(IssueStatus::Draft)?;
        self.status = IssueStatus::Sending;
        self.rendition = Some(rendition);
        self.postal_address = Some(postal_address);
        self.sent = Some(sent);
        self.version = self.version.next();
        Ok(())
    }

    /// Stops an Issue that is Sending or Sent. What was already delivered cannot be recalled.
    pub fn cancel(&mut self, cancelled: Stamp) -> Result<(), WrongIssueStatus> {
        if !matches!(self.status, IssueStatus::Sending | IssueStatus::Sent) {
            return Err(WrongIssueStatus(self.status));
        }
        self.status = IssueStatus::Cancelled;
        self.cancelled = Some(Cancellation {
            at: cancelled.at,
            by: Some(cancelled.by),
        });
        self.version = self.version.next();
        Ok(())
    }

    /// Cancels it with no Account acting, because its Newsletter stopped being Published while
    /// it was Sending: nobody may receive it any more.
    pub fn withdraw(&mut self, at: DateTime<Utc>) -> Result<(), WrongIssueStatus> {
        self.require(IssueStatus::Sending)?;
        self.status = IssueStatus::Cancelled;
        self.cancelled = Some(Cancellation { at, by: None });
        self.version = self.version.next();
        Ok(())
    }

    /// Every Issue Email owed for it has been recorded.
    pub fn finish_sending(&mut self) -> Result<(), WrongIssueStatus> {
        self.require(IssueStatus::Sending)?;
        self.status = IssueStatus::Sent;
        self.version = self.version.next();
        Ok(())
    }

    fn require(&self, status: IssueStatus) -> Result<(), WrongIssueStatus> {
        if self.status == status {
            Ok(())
        } else {
            Err(WrongIssueStatus(self.status))
        }
    }

    pub fn id(&self) -> &IssueId {
        &self.id
    }

    pub fn newsletter_id(&self) -> &NewsletterId {
        &self.newsletter_id
    }

    pub fn subject(&self) -> &IssueSubject {
        &self.subject
    }

    pub fn body(&self) -> &IssueBody {
        &self.body
    }

    pub fn status(&self) -> IssueStatus {
        self.status
    }

    pub fn created(&self) -> &Stamp {
        &self.created
    }

    pub fn sent(&self) -> Option<&Stamp> {
        self.sent.as_ref()
    }

    pub fn cancelled(&self) -> Option<&Cancellation> {
        self.cancelled.as_ref()
    }

    pub fn rendition(&self) -> Option<&Rendition> {
        self.rendition.as_ref()
    }

    pub fn postal_address(&self) -> Option<&PostalAddress> {
        self.postal_address.as_ref()
    }

    pub fn version(&self) -> IssueVersion {
        self.version
    }

    pub fn audience_count(&self) -> u64 {
        self.audience_count
    }
}

#[cfg(test)]
mod tests {
    use super::{Issue, IssueChanges, WrongIssueStatus};
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::entities::newsletter::Stamp;
    use crate::domain::newsletter::values::issue_body::IssueBody;
    use crate::domain::newsletter::values::issue_status::IssueStatus::{self, *};
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::newsletter::values::rendition::Rendition;
    use crate::domain::shared::ids::AccountId;
    use chrono::{TimeZone, Utc};

    fn stamp(second: u32) -> Stamp {
        Stamp {
            at: Utc.with_ymd_and_hms(2026, 12, 5, 10, 0, second).unwrap(),
            by: AccountId::new(),
        }
    }

    fn subject(raw: &str) -> IssueSubject {
        IssueSubject::new(raw).unwrap()
    }

    fn body(raw: &str) -> IssueBody {
        IssueBody::new(raw).unwrap()
    }

    fn address() -> crate::domain::access::values::PostalAddress {
        crate::domain::access::values::PostalAddress::new("1 Main Street\nNairobi").unwrap()
    }

    fn rendition() -> Rendition {
        Rendition::new("<p>Hi</p>".into(), "Hi".into()).unwrap()
    }

    fn draft() -> Issue {
        Issue::draft(NewsletterId::new(), subject("First"), body("Hi"), stamp(0))
    }

    fn in_status(status: IssueStatus) -> Issue {
        let mut issue = draft();
        if status != Draft {
            issue
                .begin_sending(rendition(), address(), stamp(1))
                .unwrap();
        }
        match status {
            Sent => issue.finish_sending().unwrap(),
            Cancelled => issue.cancel(stamp(2)).unwrap(),
            _ => {}
        }
        issue
    }

    #[test]
    fn a_new_issue_is_a_draft_with_nothing_sent() {
        let issue = draft();
        assert_eq!(issue.status(), Draft);
        assert!(issue.sent().is_none() && issue.rendition().is_none());
        assert_eq!(issue.audience_count(), 0);
    }

    #[test]
    fn editing_a_draft_names_only_what_changed() {
        let mut issue = draft();
        let changed = issue
            .edit(IssueChanges {
                subject: Some(subject("First")),
                body: Some(body("Hello")),
            })
            .unwrap();
        assert_eq!(changed, ["body"]);
        assert_eq!(issue.body().as_ref(), "Hello");
    }

    #[test]
    fn only_a_draft_can_be_edited_or_deleted() {
        for status in [Sending, Sent, Cancelled] {
            let mut issue = in_status(status);
            assert_eq!(
                issue.edit(IssueChanges::default()),
                Err(WrongIssueStatus(status))
            );
            assert_eq!(issue.ensure_deletable(), Err(WrongIssueStatus(status)));
        }
        assert!(draft().ensure_deletable().is_ok());
    }

    #[test]
    fn send_freezes_the_rendition_and_stamps_the_moment() {
        let mut issue = draft();
        let sent = stamp(1);
        issue.begin_sending(rendition(), address(), sent).unwrap();
        assert_eq!(issue.status(), Sending);
        assert_eq!(issue.sent(), Some(&sent));
        assert_eq!(issue.rendition(), Some(&rendition()));
    }

    #[test]
    fn only_a_draft_can_be_sent() {
        for status in [Sending, Sent, Cancelled] {
            let mut issue = in_status(status);
            assert_eq!(
                issue.begin_sending(rendition(), address(), stamp(3)),
                Err(WrongIssueStatus(status))
            );
        }
    }

    #[test]
    fn a_withdrawn_issue_is_cancelled_by_no_account() {
        let mut issue = in_status(Sending);
        let before = issue.version();

        issue.withdraw(stamp(3).at).unwrap();

        assert_eq!(issue.status(), Cancelled);
        assert_eq!(
            issue.cancelled().map(|c| (c.at, c.by)),
            Some((stamp(3).at, None))
        );
        assert_eq!(issue.version(), before.next());
    }

    #[test]
    fn a_sending_or_sent_issue_can_be_cancelled() {
        for status in [Sending, Sent] {
            let mut issue = in_status(status);
            let before = issue.version();
            let by = stamp(3);

            issue.cancel(by).unwrap();

            assert_eq!(issue.status(), Cancelled);
            assert_eq!(
                issue.cancelled().map(|c| (c.at, c.by)),
                Some((by.at, Some(by.by)))
            );
            assert_eq!(issue.version(), before.next());
        }
        for status in [Draft, Cancelled] {
            let mut issue = in_status(status);
            assert_eq!(issue.cancel(stamp(3)), Err(WrongIssueStatus(status)));
            assert_eq!(issue.status(), status);
        }
    }

    #[test]
    fn only_a_sending_issue_can_be_finished_or_withdrawn() {
        for status in [Draft, Sent, Cancelled] {
            let mut issue = in_status(status);
            assert_eq!(issue.finish_sending(), Err(WrongIssueStatus(status)));
            assert_eq!(issue.withdraw(stamp(3).at), Err(WrongIssueStatus(status)));
            assert_eq!(issue.status(), status);
        }
        let cancelled = in_status(Cancelled);
        assert_eq!(cancelled.cancelled().map(|s| s.at), Some(stamp(2).at));
    }
}
