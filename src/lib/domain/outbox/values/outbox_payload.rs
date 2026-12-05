use crate::domain::outbox::values::outbox_kind::OutboxKind;
use uuid::Uuid;

/// A message the application owes. Every payload names its kind and the row it is about.
pub trait OutboxPayload: Clone + Send + Sync + 'static {
    fn kind(&self) -> OutboxKind;
    fn subject_id(&self) -> Uuid;
}
