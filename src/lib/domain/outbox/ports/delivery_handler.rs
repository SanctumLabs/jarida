use std::future::Future;

use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// Delivers one claimed message and says how it went. The relay owns claiming, retrying and
/// completing; the handler only decides.
pub trait DeliveryHandlerPort: Send + Sync + Clone + 'static {
    /// The kinds this handler delivers. The relay claims only these.
    fn kinds(&self) -> Vec<OutboxKind>;

    fn deliver(&self, message: &ClaimedMessage) -> impl Future<Output = DeliveryResult> + Send;
}

/// Delivers a claimed batch and says how each message went. The relay's lanes are built on this:
/// a handler that sends one message at a time is wrapped in [`Serial`]; one that can hand the
/// whole batch to the email service in one go (the bulk lane) implements it directly.
pub trait BatchDeliveryHandlerPort: Send + Sync + Clone + 'static {
    /// The kinds this handler delivers. The relay claims only these.
    fn kinds(&self) -> Vec<OutboxKind>;

    /// One result per message, in the order of `messages`. A result missing at the end is
    /// treated as a retryable failure of that message.
    fn deliver_batch(
        &self,
        messages: &[ClaimedMessage],
    ) -> impl Future<Output = Vec<DeliveryResult>> + Send;

    /// How many messages to hand to [`Self::deliver_batch`] at a time. Each part of a claimed
    /// batch is completed before the next starts, and a stop releases the parts not started.
    fn part_size(&self) -> usize {
        usize::MAX
    }
}

/// Delivers a batch one message at a time, in order, with the handler it wraps.
#[derive(Debug, Clone)]
pub struct Serial<H>(pub H);

impl<H: DeliveryHandlerPort> BatchDeliveryHandlerPort for Serial<H> {
    fn kinds(&self) -> Vec<OutboxKind> {
        self.0.kinds()
    }

    async fn deliver_batch(&self, messages: &[ClaimedMessage]) -> Vec<DeliveryResult> {
        let mut results = Vec::with_capacity(messages.len());
        for message in messages {
            results.push(self.0.deliver(message).await);
        }
        results
    }

    fn part_size(&self) -> usize {
        1
    }
}
