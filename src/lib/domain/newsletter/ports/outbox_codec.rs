use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// `NewsletterOutboxCodecPort` turns a [`NewsletterOutbox`] into the payload the outbox stores, and
/// back. The format is the adapter's concern; the domain never reads it.
pub trait NewsletterOutboxCodecPort: Send + Sync + Clone + 'static {
    fn encode(&self, payload: &NewsletterOutbox) -> EncodedPayload;

    /// # Errors
    ///
    /// - The payload's version is unknown, `kind` is not a newsletter kind, or the payload does
    ///   not hold what that kind needs.
    fn decode(
        &self,
        kind: OutboxKind,
        payload: &EncodedPayload,
    ) -> Result<NewsletterOutbox, anyhow::Error>;
}
