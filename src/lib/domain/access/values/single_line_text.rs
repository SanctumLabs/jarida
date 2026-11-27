use thiserror::Error;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SingleLineTextError {
    #[error("must not be empty")]
    Empty,

    #[error("must be at most {max} characters long")]
    TooLong { max: usize },

    #[error("must not contain '{0}'")]
    ForbiddenCharacter(char),

    #[error(
        "must not contain control characters such as tabs, or line breaks where one line is expected"
    )]
    ControlCharacter,
}

/// Trims `raw`, then requires 1 to `max` characters and no `<` or `>`, which would be markup
/// where a name is shown. Names refuse every control character, line breaks included, because
/// they go into email subjects; a description (`allow_newlines`) accepts `\n` only.
pub(super) fn parse_text(
    raw: &str,
    max: usize,
    allow_newlines: bool,
) -> Result<String, SingleLineTextError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(SingleLineTextError::Empty);
    }
    if text.graphemes(true).count() > max {
        return Err(SingleLineTextError::TooLong { max });
    }
    if let Some(c) = text.chars().find(|c| matches!(c, '<' | '>')) {
        return Err(SingleLineTextError::ForbiddenCharacter(c));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !(allow_newlines && c == '\n'))
    {
        return Err(SingleLineTextError::ControlCharacter);
    }
    Ok(text.to_string())
}

pub(super) fn parse_single_line(raw: &str, max: usize) -> Result<String, SingleLineTextError> {
    parse_text(raw, max, false)
}
