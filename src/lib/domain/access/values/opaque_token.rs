use std::fmt::{Debug, Formatter};
use thiserror::Error;
use uuid::Uuid;

const TOKEN_LENGTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("token must be {TOKEN_LENGTH} lowercase hexadecimal characters")]
pub struct OpaqueTokenError;

/// Defines a secret that is 64 lowercase hexadecimal characters. Generated ones concatenate two
/// v4 UUIDs, 244 random bits from the operating system's secure random number generator.
macro_rules! opaque_token {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        /// Redacted: a token in a log line or a `{:?}` dump would let its reader use it.
        impl Debug for $name {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(<redacted>)"))
            }
        }

        impl $name {
            pub fn generate() -> Self {
                Self(format!(
                    "{}{}",
                    Uuid::new_v4().simple(),
                    Uuid::new_v4().simple()
                ))
            }

            pub fn new(raw: &str) -> Result<Self, OpaqueTokenError> {
                let well_formed = raw.len() == TOKEN_LENGTH
                    && raw.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
                if well_formed {
                    Ok(Self(raw.to_string()))
                } else {
                    Err(OpaqueTokenError)
                }
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

opaque_token!(
    /// The secret in an Invite, emailed to the invited person. Presenting it, with a password,
    /// activates their Account. It is stored only as a digest.
    InviteToken
);

opaque_token!(
    /// The secret in the email that proves an Unverified Publisher owns their Email Address.
    /// Presenting it makes their Account Active. It is stored only as a digest.
    VerificationToken
);

opaque_token!(
    /// The secret that keeps a Session alive: exchanged for a new access token and a new
    /// Refresh Token. It is stored only as a digest.
    RefreshToken
);

#[cfg(test)]
mod tests {
    use super::{InviteToken, RefreshToken, VerificationToken};
    use claims::assert_err;

    macro_rules! token_tests {
        ($module:ident, $token:ident) => {
            mod $module {
                use super::*;

                #[test]
                fn generated_tokens_are_64_lowercase_hex() {
                    let token = $token::generate();
                    let raw = token.as_ref();
                    assert_eq!(raw.len(), 64);
                    assert!(raw.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
                    assert_eq!($token::new(raw).unwrap(), token);
                }

                #[test]
                fn generated_tokens_differ() {
                    assert_ne!($token::generate(), $token::generate());
                }

                #[test]
                fn malformed_tokens_are_rejected() {
                    let valid = "0123456789abcdef".repeat(4);
                    for raw in [
                        valid[..63].to_string(),
                        format!("{valid}0"),
                        valid.to_uppercase(),
                        format!("{}g", &valid[..63]),
                    ] {
                        assert_err!($token::new(&raw), "{raw}");
                    }
                }

                #[test]
                fn debug_does_not_reveal_the_token() {
                    let token = $token::generate();
                    assert!(!format!("{token:?}").contains(token.as_ref()));
                }
            }
        };
    }

    token_tests!(invite, InviteToken);
    token_tests!(refresh, RefreshToken);
    token_tests!(verification, VerificationToken);
}
