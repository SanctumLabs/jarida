use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use std::fmt::{Display, Formatter};
use thiserror::Error;

const FALLBACK: &str = "newsletter";

/// The URL-friendly form of a Newsletter Name: lowercase ASCII words joined by `-`. Made once,
/// when the Newsletter is created, and never changed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slug(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "{0:?} is not a slug; expected lowercase ASCII letters and digits joined by single hyphens"
)]
pub struct SlugError(String);

impl Slug {
    /// Keeps the ASCII letters and digits of `name`, lowercased, and joins each run of them with
    /// `-`. A name with none of either becomes `newsletter`.
    pub fn from_name(name: &NewsletterName) -> Self {
        let words: Vec<String> = name
            .as_ref()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(|word| word.to_ascii_lowercase())
            .collect();

        if words.is_empty() {
            Self(FALLBACK.to_string())
        } else {
            Self(words.join("-"))
        }
    }

    /// A Slug read back from storage.
    pub fn new(raw: &str) -> Result<Self, SlugError> {
        let well_formed = !raw.is_empty()
            && raw
                .split('-')
                .all(|word| !word.is_empty() && word.chars().all(is_slug_character));
        if well_formed {
            Ok(Self(raw.to_string()))
        } else {
            Err(SlugError(raw.to_string()))
        }
    }

    /// This Slug with `-n` appended, for when the plain one is taken.
    pub fn with_suffix(&self, n: u32) -> Self {
        Self(format!("{}-{n}", self.0))
    }
}

fn is_slug_character(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

impl AsRef<str> for Slug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for Slug {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::Slug;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use claims::{assert_err, assert_ok};

    fn slug_of(name: &str) -> Slug {
        Slug::from_name(&NewsletterName::new(name).unwrap())
    }

    #[test]
    fn weekly_rust_digest_becomes_weekly_rust_digest() {
        assert_eq!(slug_of("Weekly Rust Digest").as_ref(), "weekly-rust-digest");
    }

    #[test]
    fn punctuation_and_repeated_spaces_collapse() {
        assert_eq!(slug_of("Rust!!  &  Go?").as_ref(), "rust-go");
    }

    #[test]
    fn non_ascii_only_falls_back_to_newsletter() {
        assert_eq!(slug_of("日本語ニュース").as_ref(), "newsletter");
        assert_eq!(slug_of("!!!").as_ref(), "newsletter");
    }

    #[test]
    fn suffixes_append_a_number() {
        assert_eq!(slug_of("rust").with_suffix(2).as_ref(), "rust-2");
    }

    #[test]
    fn stored_slugs_round_trip() {
        let slug = slug_of("Weekly Rust Digest");
        assert_eq!(assert_ok!(Slug::new(slug.as_ref())), slug);
        assert_ok!(Slug::new("rust-2"));
    }

    #[test]
    fn malformed_stored_slugs_are_refused() {
        for raw in [
            "", "-", "-rust", "rust-", "rust--go", "Rust", "rust go", "rüst",
        ] {
            assert_err!(Slug::new(raw), "{raw:?} should be refused");
        }
    }
}
