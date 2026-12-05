use std::fmt::{Display, Formatter};
use thiserror::Error;

const MAX_CHARACTERS: usize = 200;

/// What an Issue is called: the subject line of every Issue Email that carries it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IssueSubject(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IssueSubjectError {
    #[error("subject must not be empty")]
    Empty,

    #[error("subject must be at most {MAX_CHARACTERS} characters long")]
    TooLong,

    /// A line break in an email subject would start a new header.
    #[error("subject must not contain control characters such as line breaks or tabs")]
    ControlCharacter,
}

impl IssueSubject {
    /// Surrounding whitespace is dropped; what remains must be 1 to 200 characters with no
    /// control character, line breaks included. Punctuation is free: the subject is escaped
    /// wherever it is shown.
    pub fn new(raw: &str) -> Result<Self, IssueSubjectError> {
        let subject = raw.trim();
        if subject.is_empty() {
            return Err(IssueSubjectError::Empty);
        }
        if subject.chars().count() > MAX_CHARACTERS {
            return Err(IssueSubjectError::TooLong);
        }
        if subject.chars().any(char::is_control) {
            return Err(IssueSubjectError::ControlCharacter);
        }
        Ok(Self(subject.to_string()))
    }
}

impl AsRef<str> for IssueSubject {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for IssueSubject {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{IssueSubject, IssueSubjectError};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn punctuation_is_allowed_and_whitespace_trimmed() {
        let subject = IssueSubject::new("  Issue #3: what's new (part 1) \"now\" ").unwrap();
        assert_eq!(subject.as_ref(), "Issue #3: what's new (part 1) \"now\"");
    }

    #[test]
    fn two_hundred_characters_is_allowed_and_one_more_is_refused() {
        assert_ok!(IssueSubject::new(&"é".repeat(200)));
        assert_err_eq!(
            IssueSubject::new(&"a".repeat(201)),
            IssueSubjectError::TooLong
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(IssueSubject::new("  "), IssueSubjectError::Empty);
    }

    #[test]
    fn line_breaks_and_other_control_characters_are_refused() {
        for raw in ["a\nb", "a\rb", "a\tb", "a\u{7}b"] {
            assert_err_eq!(IssueSubject::new(raw), IssueSubjectError::ControlCharacter);
        }
    }
}
