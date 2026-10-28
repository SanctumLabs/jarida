use std::fmt::{Display, Formatter};
use thiserror::Error;
use validator::ValidateEmail;

/// A validated email address wrapper.
///
/// `EmailAddress` ensures that the contained string conforms to standard email
/// formatting rules (RFC 5322) using the `validator` crate.
///
/// ### Integrity Guarantees
/// * **Format Validation**: Only strings that pass a rigorous email syntax check
///   can be converted into a `EmailAddress`.
/// * **Immutability**: Once created, the inner value cannot be modified,
///   preserving the validity of the data throughout its lifecycle.
///
/// ### Usage
/// This type should be used in the domain layer wherever an email address is required
#[derive(Clone, Debug, PartialOrd, PartialEq, Ord, Eq, Hash)]
pub struct EmailAddress(String);

impl EmailAddress {
    pub fn new(raw: &str) -> Result<Self, EmailAddressError> {
        let email_address = raw.trim();
        if email_address.validate_email() {
            Ok(Self(email_address.to_string()))
        } else {
            Err(EmailAddressError {
                invalid_email: email_address.to_string(),
            })
        }
    }
}

impl AsRef<str> for EmailAddress {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for EmailAddress {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Error)]
#[error("{invalid_email} is not a valid email address")]
pub struct EmailAddressError {
    pub invalid_email: String,
}

#[cfg(test)]
mod email_address_tests {
    use super::EmailAddress;
    use claims::assert_err;
    use fake::Fake;
    use fake::faker::internet::en::SafeEmail;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn empty_string_is_rejected() {
        let email = "";
        assert_err!(EmailAddress::new(email));
    }

    #[test]
    fn email_missing_symbol_is_rejected() {
        let email = "JohnDoedomain.com";
        assert_err!(EmailAddress::new(email));
    }

    #[test]
    fn email_missing_subject_is_rejected() {
        let email = "@domain.com";
        assert_err!(EmailAddress::new(email));
    }

    #[derive(Debug, Clone)]
    struct ValidateEmailFixture(pub String);

    impl quickcheck::Arbitrary for ValidateEmailFixture {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            let mut rng = StdRng::seed_from_u64(u64::arbitrary(g));
            let email = SafeEmail().fake_with_rng(&mut rng);

            Self(email)
        }
    }

    #[quickcheck_macros::quickcheck]
    fn valid_email_are_parsed_successfully(valid_email: ValidateEmailFixture) -> bool {
        EmailAddress::new(valid_email.0.as_str()).is_ok()
    }
}
