use crate::domain::newsletter::values::safe_string::SafeString;
use std::fmt::{Display, Formatter};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubscriptionName(SafeString);

#[derive(Clone, Debug, Error)]
#[error("subscription name cannot be empty")]
pub struct SubscriptionNameError;

impl SubscriptionName {
    pub fn new(raw: &str) -> Result<Self, SubscriptionNameError> {
        let safe_string = SafeString::parse(raw.to_string()).map_err(|_| SubscriptionNameError)?;
        Ok(Self(safe_string))
    }
}

impl Display for SubscriptionName {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.as_ref())
    }
}
