use crate::domain::access::values::PostalAddress;
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::values::issue_subject::IssueSubject;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::rendition::Rendition;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
use crate::domain::outbox::values::enums::SendError;
use crate::domain::outbox::values::ids::OutboxMessageId;

/// One Subscriber's copy of a Sent Issue, as the mailer needs it.
#[derive(Clone, Copy)]
pub struct IssueEmail<'a> {
    pub newsletter_id: &'a NewsletterId,
    pub newsletter_name: &'a NewsletterName,
    pub subject: &'a IssueSubject,
    /// The Issue as rendered at Send.
    pub rendition: &'a Rendition,
    /// Printed in the footer, as frozen at Send.
    pub postal_address: &'a PostalAddress,
    /// The Subscription's token, for the footer's Unsubscribe link and the one-click
    /// `List-Unsubscribe` header.
    pub unsubscribe_token: &'a UnsubscribeToken,
}

/// One message of a batch: the outbox message's id, which is its idempotency key, and the
/// Subscriber's copy of the Issue.
#[derive(Clone, Copy)]
pub struct IssueBatchItem<'a> {
    pub key: &'a OutboxMessageId,
    pub subscriber: &'a Subscriber,
    pub email: IssueEmail<'a>,
}

/// `IssueMailerPort` hands Issue Emails to the email service on behalf of the outbox.
pub trait IssueMailerPort: Send + Sync + Clone + 'static {
    /// Send `subscriber` their copy of an Issue, with a footer (the Postal Address and an
    /// Unsubscribe link) and the list headers mailbox providers require of bulk mail. Every
    /// attempt of one outbox message passes the same `key`, sent as the idempotency key.
    ///
    /// # Errors
    ///
    /// - [`SendError::Retryable`] when trying again later may succeed.
    /// - [`SendError::Rejected`] when the service refused the message for good.
    ///
    /// The error text never includes a response body, an address or a token.
    fn send_issue(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        email: IssueEmail<'_>,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Send a batch of Issue Emails, answering one result per item, in order, so one refused
    /// address never fails the rest. Each item keeps its own idempotency key, so a whole-batch
    /// failure may be retried item by item. By default the items go out one at a time with
    /// [`IssueMailerPort::send_issue`]; an adapter for a batch endpoint, or one that sends
    /// concurrently, overrides it.
    fn send_batch(
        &self,
        items: &[IssueBatchItem<'_>],
    ) -> impl Future<Output = Vec<Result<(), SendError>>> + Send {
        async move {
            let mut results = Vec::with_capacity(items.len());
            for item in items {
                results.push(self.send_issue(item.key, item.subscriber, item.email).await);
            }
            results
        }
    }
}
