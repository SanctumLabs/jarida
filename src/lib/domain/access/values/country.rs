use thiserror::Error;

/// Where a Publisher is based: an ISO 3166-1 alpha-2 code such as `GB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Country([u8; 2]);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("country must be two uppercase letters, such as GB")]
pub struct CountryError;

impl Country {
    /// Exactly two uppercase ASCII letters. The shape is checked, not membership of the ISO list,
    /// since the repository holds no list of assigned codes.
    pub fn new(raw: &str) -> Result<Self, CountryError> {
        match raw.as_bytes() {
            [a, b] if a.is_ascii_uppercase() && b.is_ascii_uppercase() => Ok(Self([*a, *b])),
            _ => Err(CountryError),
        }
    }
}

impl AsRef<str> for Country {
    fn as_ref(&self) -> &str {
        // Both bytes are ASCII uppercase letters, which `new` guarantees.
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::Country;
    use claims::{assert_err, assert_ok};

    #[test]
    fn two_uppercase_letters_are_allowed() {
        for code in ["GB", "KE"] {
            assert_eq!(Country::new(code).unwrap().as_ref(), code);
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for code in ["gb", "Gb", "XX1", "ZZZ", "G", "", "1A", "É1", " GB"] {
            assert_err!(Country::new(code), "{code:?}");
        }
        assert_ok!(Country::new("ZZ"));
    }
}
