use std::fmt::{Debug, Formatter};
use thiserror::Error;

const MIN_LENGTH: usize = 12;
const MAX_LENGTH: usize = 128;

/// The secret an Account types to log in, before it is hashed.
///
/// A password is 12 to 128 Unicode characters and is kept exactly as typed: surrounding spaces
/// count. Only [`Password::expose`] reveals it, so a leak has to be deliberate.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

/// Redacted: a password in a log line or a `{:?}` dump would give its reader the Account.
impl Debug for Password {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PasswordError {
    #[error("password must be at least {min} characters")]
    TooShort { min: usize },

    #[error("password must be at most {max} characters")]
    TooLong { max: usize },
}

impl Password {
    pub fn new(raw: &str) -> Result<Self, PasswordError> {
        let length = raw.chars().count();
        if length < MIN_LENGTH {
            return Err(PasswordError::TooShort { min: MIN_LENGTH });
        }
        if length > MAX_LENGTH {
            return Err(PasswordError::TooLong { max: MAX_LENGTH });
        }
        Ok(Self(raw.to_string()))
    }

    /// The password itself, for hashing or verifying. Never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Password, PasswordError};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn twelve_characters_is_enough() {
        assert_ok!(Password::new("abcdefghijkl"));
    }

    #[test]
    fn eleven_characters_is_too_short() {
        assert_err_eq!(
            Password::new("abcdefghijk"),
            PasswordError::TooShort { min: 12 }
        );
    }

    #[test]
    fn one_hundred_and_twenty_eight_multibyte_characters_are_allowed() {
        assert_ok!(Password::new(&"é".repeat(128)));
    }

    #[test]
    fn one_hundred_and_twenty_nine_are_too_long() {
        assert_err_eq!(
            Password::new(&"é".repeat(129)),
            PasswordError::TooLong { max: 128 }
        );
    }

    #[test]
    fn surrounding_spaces_are_kept() {
        assert_eq!(
            Password::new("  correct horse  ").unwrap().expose(),
            "  correct horse  "
        );
    }

    #[test]
    fn debug_does_not_reveal_the_password() {
        let password = Password::new("correct horse battery").unwrap();
        assert!(!format!("{password:?}").contains("correct horse"));
    }
}
