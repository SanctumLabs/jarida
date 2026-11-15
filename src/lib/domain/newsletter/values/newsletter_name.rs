use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use std::fmt::{Display, Formatter};
use thiserror::Error;

const MAX_CHARACTERS: usize = 100;

/// What a Newsletter is called. Unique among Newsletters that are not Permanently Deleted,
/// ignoring letter case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NewsletterName(SafeString);

/// Why a raw string is not a [`NewsletterName`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NewsletterNameError {
    #[error("newsletter name {0}")]
    Invalid(#[from] SafeStringError),

    /// The name is placed in email subjects, where a line break would start a new header.
    #[error(
        "newsletter name must not contain control characters such as line breaks or tabs, \
         because it is used in email subjects"
    )]
    ControlCharacter,
}

impl NewsletterName {
    /// Surrounding whitespace is dropped; what remains must be 1 to 100 characters, follow the
    /// [`SafeString`] character rules, and contain no control character (`char::is_control`),
    /// line breaks included. Unlike a Description, the name goes into email subjects.
    pub fn new(raw: &str) -> Result<Self, NewsletterNameError> {
        let name = SafeString::parse_up_to(raw.trim().to_string(), MAX_CHARACTERS)?;
        if name.as_ref().chars().any(char::is_control) {
            return Err(NewsletterNameError::ControlCharacter);
        }
        Ok(Self(name))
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
            NewsletterNameError::Invalid(SafeStringError::TooLong { max: 100 })
        );
    }

    #[test]
    fn a_blank_name_is_refused() {
        assert_err_eq!(
            NewsletterName::new("   "),
            NewsletterNameError::Invalid(SafeStringError::Empty)
        );
    }

    /// The name goes into email subjects, where a line break could start a new header.
    #[test]
    fn a_name_with_a_control_character_is_refused() {
        for raw in [
            "Weekly\nRust",
            "Weekly\r\nRust",
            "Weekly\tRust",
            "Weekly\u{7}Rust",
            "Weekly\u{85}Rust",
        ] {
            let refused = NewsletterName::new(raw);

            assert_err_eq!(
                refused.clone(),
                NewsletterNameError::ControlCharacter,
                "{raw:?}"
            );
            assert!(
                refused.unwrap_err().to_string().contains("email subject"),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn surrounding_line_breaks_are_trimmed_away() {
        let name = assert_ok!(NewsletterName::new("\nWeekly Rust\r\n"));
        assert_eq!(name.as_ref(), "Weekly Rust");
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
