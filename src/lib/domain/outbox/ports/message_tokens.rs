use crate::domain::outbox::values::ids::OutboxMessageId;
use std::fmt;

/// A secret derived from an outbox message id: the invite or verification token an email carries.
/// Redacted in `Debug`, because a token in a log line lets its reader use it.
#[derive(Clone, PartialEq, Eq)]
pub struct DerivedToken(String);

impl DerivedToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DerivedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DerivedToken(<redacted>)")
    }
}

/// Derives the token an email carries from the id of its outbox message, so the token is never
/// stored: the same id always gives the same token, and only the holder of the key can compute it.
pub trait MessageTokensPort: Send + Sync + Clone + 'static {
    fn derive(&self, id: &OutboxMessageId) -> DerivedToken;
}
