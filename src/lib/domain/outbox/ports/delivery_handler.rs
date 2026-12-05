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
