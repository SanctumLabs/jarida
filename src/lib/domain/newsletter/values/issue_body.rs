use thiserror::Error;

/// The most bytes an Issue Body may hold.
pub const MAX_BODY_BYTES: usize = 100 * 1024;

/// What an Issue says, as Markdown. It is rendered to HTML and plain text once, at Send.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IssueBody(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IssueBodyError {
    #[error("body must not be empty")]
    Empty,

    #[error("body must be at most {MAX_BODY_BYTES} bytes long")]
    TooLong,

    #[error("body must not contain a NUL character")]
    ContainsNul,
}

impl IssueBody {
    /// Must not be blank, must be at most [`MAX_BODY_BYTES`] bytes, and must not contain NUL,
    /// which Postgres `text` cannot store. Kept exactly as written: whitespace and other control
    /// characters such as tabs are meaningful in Markdown.
    pub fn new(raw: &str) -> Result<Self, IssueBodyError> {
        if raw.trim().is_empty() {
            return Err(IssueBodyError::Empty);
        }
        if raw.len() > MAX_BODY_BYTES {
            return Err(IssueBodyError::TooLong);
        }
        if raw.contains('\0') {
            return Err(IssueBodyError::ContainsNul);
        }
        Ok(Self(raw.to_string()))
    }
}

impl AsRef<str> for IssueBody {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{IssueBody, IssueBodyError, MAX_BODY_BYTES};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn markdown_is_kept_as_written() {
        let raw = "# Hello\n\n    indented code\n";
        assert_eq!(IssueBody::new(raw).unwrap().as_ref(), raw);
    }

    #[test]
    fn the_limit_is_in_bytes() {
        assert_ok!(IssueBody::new(&"a".repeat(MAX_BODY_BYTES)));
        assert_err_eq!(
            IssueBody::new(&"a".repeat(MAX_BODY_BYTES + 1)),
            IssueBodyError::TooLong
        );
    }

    #[test]
    fn nul_is_refused() {
        assert_err_eq!(IssueBody::new("hello\0world"), IssueBodyError::ContainsNul);
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(IssueBody::new(" \n\t"), IssueBodyError::Empty);
    }
}
