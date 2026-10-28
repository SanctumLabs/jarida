use unicode_segmentation::UnicodeSegmentation;

/// A validated, non-empty, and sanitized string wrapper.
///
/// `SafeString` ensures that the contained data is suitable for display and storage
/// by enforcing length limits and prohibiting characters commonly used in
/// injection attacks or formatting exploits.
///
/// ### Constraints
/// 1. **Non-Empty**: Cannot be empty or consist solely of whitespace.
/// 2. **Length**: Must be 256 graphemes or fewer (Unicode-aware).
/// 3. **Sanitized**: Cannot contain specific forbidden symbols: `[ ] / ( ) " < > \ { }`.
///
/// ### Use Case
/// Use this type for any user-provided text that needs to be displayed in the UI
/// or passed through the system without risking basic injection or layout breakage.
#[derive(Debug, Clone, Hash, Eq, PartialEq, PartialOrd, Ord)]
pub struct SafeString(String);

impl SafeString {
    /// Parses and validates a raw string into a `SafeString`.
    ///
    /// This is the only way to create a `SafeString`, ensuring the "Always-Valid"
    /// property of the domain model.
    ///
    /// ### Arguments
    /// * `s` - The raw `String` to be validated.
    ///
    /// ### Errors
    /// Returns a `String` error message if any validation constraint is violated:
    /// * **Length Error**: If the string exceeds 256 Unicode graphemes.
    /// * **Format Error**: If the string is empty or contains forbidden characters.
    ///
    /// ### Examples
    ///
    /// **Valid Input:**
    /// ```ignore
    /// # use crate::domain::SafeString;
    /// let name = SafeString::parse("Jane Doe".to_string());
    /// assert!(name.is_ok());
    /// ```
    ///
    /// **Invalid Input (Forbidden Character):**
    /// ```ignore
    /// # use crate::domain::SafeString;
    /// let bad_input = SafeString::parse("user<script>".to_string());
    /// assert!(bad_input.is_err());
    /// ```
    ///
    /// **Invalid Input (Too Long):**
    /// ```ignore
    /// # use crate::domain::SafeString;
    /// let long_str = "a".repeat(257);
    /// assert!(SafeString::parse(long_str).is_err());
    /// ```
    pub fn parse(s: String) -> Result<SafeString, String> {
        let is_empty_or_whitespaces = s.trim().is_empty();

        let is_too_long = s.graphemes(true).count() > 256;

        let forbidden_characters = ['[', ']', '/', '(', ')', '"', '<', '>', '\\', '{', '}'];
        let contains_forbidden_characters = s.chars().any(|g| forbidden_characters.contains(&g));

        if is_empty_or_whitespaces || is_too_long || contains_forbidden_characters {
            Err(format!("{} is not a valid subscriber name.", s))
        } else {
            Ok(Self(s))
        }
    }
}

impl AsRef<str> for SafeString {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::safe_string::SafeString;
    use claims::{assert_err, assert_ok};

    #[test]
    fn a_grapheme_long_name_is_valid() {
        let name = "ë".repeat(256);
        assert_ok!(SafeString::parse(name));
    }

    #[test]
    fn a_name_longer_than_256_graphemes_is_rejected() {
        let name = "a".repeat(257);
        assert_err!(SafeString::parse(name));
    }

    #[test]
    fn whitespace_only_names_are_rejected() {
        let name = " ".to_string();
        assert_err!(SafeString::parse(name));
    }

    #[test]
    fn empty_string_is_rejected() {
        let name = "".to_string();
        assert_err!(SafeString::parse(name));
    }

    #[test]
    fn names_containing_an_invalid_character_are_rejected() {
        for name in &['[', ']', '/', '(', ')', '"', '<', '>', '\\', '{', '}'] {
            let name = name.to_string();
            assert_err!(SafeString::parse(name));
        }
    }

    #[test]
    fn a_valid_name_is_parsed_successfully() {
        let name = "John Doe".to_string();
        assert_ok!(SafeString::parse(name));
    }
}
