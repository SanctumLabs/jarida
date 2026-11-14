use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

/// How long a Refresh Token stays usable after it is issued. Each rotation issues a new one, so a
/// Session lasts as long as it is used at least this often.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RefreshTokenLifetime(TimeDelta);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RefreshTokenLifetimeError {
    #[error("refresh token lifetime must be at least one day")]
    Empty,
}

impl RefreshTokenLifetime {
    pub fn from_days(days: u32) -> Result<Self, RefreshTokenLifetimeError> {
        if days == 0 {
            return Err(RefreshTokenLifetimeError::Empty);
        }
        Ok(Self(TimeDelta::days(i64::from(days))))
    }

    pub fn expires_at(&self, issued: &DateTime<Utc>) -> DateTime<Utc> {
        *issued + self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{RefreshTokenLifetime, RefreshTokenLifetimeError};
    use chrono::{TimeDelta, Utc};
    use claims::assert_err_eq;

    #[test]
    fn seven_days() {
        let issued = Utc::now();
        assert_eq!(
            RefreshTokenLifetime::from_days(7)
                .unwrap()
                .expires_at(&issued),
            issued + TimeDelta::days(7)
        );
    }

    #[test]
    fn zero_days_is_refused() {
        assert_err_eq!(
            RefreshTokenLifetime::from_days(0),
            RefreshTokenLifetimeError::Empty
        );
    }
}
