use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use std::fmt::{Display, Formatter};
use thiserror::Error;

/// The name a Subscriber gives when subscribing, used to address them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubscriberName(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("subscriber name {0}")]
pub struct SubscriberNameError(#[from] SafeStringError);

impl SubscriberName {
    pub fn new(raw: &str) -> Result<Self, SubscriberNameError> {
        Ok(Self(SafeString::parse(raw.to_string())?))
    }
}

impl AsRef<str> for SubscriberName {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

impl Display for SubscriberName {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::SubscriberName;
    use claims::assert_err;

    #[test]
    fn rejection_names_the_reason() {
        let err = assert_err!(SubscriberName::new("Ursula <script>"));
        assert_eq!(err.to_string(), "subscriber name must not contain '<'");
    }
}
