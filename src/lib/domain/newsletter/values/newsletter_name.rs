use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use std::fmt::{Display, Formatter};
use thiserror::Error;

const MAX_CHARACTERS: usize = 100;

/// What a Newsletter is called. Unique among Newsletters that are not Permanently Deleted,
/// ignoring letter case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NewsletterName(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("newsletter name {0}")]
pub struct NewsletterNameError(#[from] SafeStringError);

impl NewsletterName {
    /// Surrounding whitespace is dropped; what remains must be 1 to 100 characters.
    pub fn new(raw: &str) -> Result<Self, NewsletterNameError> {
        Ok(Self(SafeString::parse_up_to(
            raw.trim().to_string(),
            MAX_CHARACTERS,
        )?))
    }

    /// The lowercased name, which is what uniqueness is decided on.
    pub fn key(&self) -> String {
        self.as_ref().to_lowercase()
    }
}

impl AsRef<str> for NewsletterName {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

impl Display for NewsletterName {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::{NewsletterName, NewsletterNameError};
    use crate::domain::newsletter::values::safe_string::SafeStringError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn names_are_trimmed() {
        let name = assert_ok!(NewsletterName::new("  Weekly Rust  "));
        assert_eq!(name.as_ref(), "Weekly Rust");
    }

    #[test]
    fn a_100_character_name_is_allowed() {
        assert_ok!(NewsletterName::new(&"a".repeat(100)));
    }

    #[test]
    fn a_101_character_name_is_refused() {
        assert_err_eq!(
            NewsletterName::new(&"a".repeat(101)),
            NewsletterNameError(SafeStringError::TooLong { max: 100 })
        );
    }

    #[test]
    fn a_blank_name_is_refused() {
        assert_err_eq!(
            NewsletterName::new("   "),
            NewsletterNameError(SafeStringError::Empty)
        );
    }

    #[test]
    fn names_differing_only_in_case_share_a_key() {
        let a = NewsletterName::new("Weekly Rust").unwrap();
        let b = NewsletterName::new("WEEKLY rust").unwrap();

        assert_ne!(a, b);
        assert_eq!(a.key(), b.key());
        assert_eq!(a.key(), "weekly rust");
    }
}
