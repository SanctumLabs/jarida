use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How long an Invite stays usable after it is issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InviteExpiry(TimeDelta);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InviteExpiryError {
    #[error("invite expiry must be at least one hour")]
    Empty,
}

impl InviteExpiry {
    pub fn from_hours(hours: u32) -> Result<Self, InviteExpiryError> {
        if hours == 0 {
            return Err(InviteExpiryError::Empty);
        }
        Ok(Self(TimeDelta::hours(i64::from(hours))))
    }

    pub fn expires_at(&self, issued: &DateTime<Utc>) -> DateTime<Utc> {
        *issued + self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{InviteExpiry, InviteExpiryError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    #[test]
    fn an_invite_expires_72_hours_after_issue() {
        let issued = Utc::now();
        assert_eq!(
            InviteExpiry::from_hours(72).unwrap().expires_at(&issued),
            issued + TimeDelta::hours(72)
        );
    }

    #[test]
    fn zero_hours_is_refused() {
        assert_err_eq!(InviteExpiry::from_hours(0), InviteExpiryError::Empty);
    }
}
