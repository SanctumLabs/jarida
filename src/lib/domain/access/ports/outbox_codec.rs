use crate::domain::access::outbox::AccessOutbox;
use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// `AccessOutboxCodecPort` turns an [`AccessOutbox`] into the payload the outbox stores, and
/// back. The format is the adapter's concern; the domain never reads it.
pub trait AccessOutboxCodecPort: Send + Sync + Clone + 'static {
    fn encode(&self, payload: &AccessOutbox) -> EncodedPayload;

    /// # Errors
    ///
    /// - The payload's version is unknown, `kind` is not an access kind, or the payload does not
    ///   hold what that kind needs.
    fn decode(
        &self,
        kind: OutboxKind,
        payload: &EncodedPayload,
    ) -> Result<AccessOutbox, anyhow::Error>;
}
