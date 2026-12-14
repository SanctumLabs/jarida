use super::single_line_text::{SingleLineTextError, parse_text};
use thiserror::Error;

const MAX_CHARACTERS: usize = 300;

/// Where a Publisher can be reached by post. Printed in the footer of every Issue Email they
/// Send, because anti-spam law (CAN-SPAM) requires a postal address in bulk mail. Free text,
/// since address formats differ by country.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PostalAddress(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("postal address {0}")]
pub struct PostalAddressError(#[from] pub SingleLineTextError);

impl PostalAddress {
    /// Surrounding whitespace is dropped; what remains must be 1 to 300 characters with no `<`
    /// or `>`. Line breaks (`\n`) are allowed; other control characters are not.
    pub fn new(raw: &str) -> Result<Self, PostalAddressError> {
        Ok(Self(parse_text(raw, MAX_CHARACTERS, true)?))
    }
}

impl AsRef<str> for PostalAddress {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{PostalAddress, PostalAddressError};
    use crate::domain::access::values::single_line_text::SingleLineTextError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn a_multi_line_address_is_allowed() {
        let address = PostalAddress::new("  1 Ngong Road\nNairobi 00100\nKenya ").unwrap();
        assert_eq!(address.as_ref(), "1 Ngong Road\nNairobi 00100\nKenya");
    }

    #[test]
    fn three_hundred_characters_is_allowed_and_one_more_is_refused() {
        assert_ok!(PostalAddress::new(&"a".repeat(300)));
        assert_err_eq!(
            PostalAddress::new(&"a".repeat(301)),
            PostalAddressError(SingleLineTextError::TooLong { max: 300 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            PostalAddress::new(" \n "),
            PostalAddressError(SingleLineTextError::Empty)
        );
    }

    #[test]
    fn other_control_characters_are_refused() {
        assert_err_eq!(
            PostalAddress::new("a\tb"),
            PostalAddressError(SingleLineTextError::ControlCharacter)
        );
    }
}
