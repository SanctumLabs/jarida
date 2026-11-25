use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use thiserror::Error;

/// Why a raw string is not a single line of text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SingleLineTextError {
    #[error("must not be empty")]
    Empty,

    #[error("must be at most {max} characters long")]
    TooLong { max: usize },

    #[error("must not contain '{0}'")]
    ForbiddenCharacter(char),

    /// Names are shown to people and put in email, where a line break would start a new header.
    #[error("must not contain control characters such as line breaks or tabs")]
    ControlCharacter,
}

impl From<SafeStringError> for SingleLineTextError {
    fn from(error: SafeStringError) -> Self {
        match error {
            SafeStringError::Empty => Self::Empty,
            SafeStringError::TooLong { max } => Self::TooLong { max },
            SafeStringError::ForbiddenCharacter(c) => Self::ForbiddenCharacter(c),
        }
    }
}

/// Trims `raw`, then applies the `SafeString` rules with a limit of `max` characters and refuses
/// control characters. The shared rule behind the Publisher Profile's name fields.
pub(super) fn parse_single_line(raw: &str, max: usize) -> Result<SafeString, SingleLineTextError> {
    let text = SafeString::parse_up_to(raw.trim().to_string(), max)?;
    if text.as_ref().chars().any(char::is_control) {
        return Err(SingleLineTextError::ControlCharacter);
    }
    Ok(text)
}
