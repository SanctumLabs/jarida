use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How long a Verification Token stays usable after it is issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VerificationExpiry(TimeDelta);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VerificationExpiryError {
    #[error("verification expiry must be at least one hour")]
    Empty,
}

impl VerificationExpiry {
    pub fn from_hours(hours: u32) -> Result<Self, VerificationExpiryError> {
        if hours == 0 {
            return Err(VerificationExpiryError::Empty);
        }
        Ok(Self(TimeDelta::hours(i64::from(hours))))
    }

    pub fn expires_at(&self, issued: &DateTime<Utc>) -> DateTime<Utc> {
        *issued + self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{VerificationExpiry, VerificationExpiryError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    #[test]
    fn a_token_expires_24_hours_after_issue() {
        let issued = Utc::now();
        assert_eq!(
            VerificationExpiry::from_hours(24)
                .unwrap()
                .expires_at(&issued),
            issued + TimeDelta::hours(24)
        );
    }

    #[test]
    fn zero_hours_is_refused() {
        assert_err_eq!(
            VerificationExpiry::from_hours(0),
            VerificationExpiryError::Empty
        );
    }
}
