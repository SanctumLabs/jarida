use std::fmt::{Debug, Formatter};

/// A password after hashing, as a PHC string (`$argon2id$...`). The domain stores and compares
/// it but never computes it: hashing is an outbound concern.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash(String);

/// Redacted: a hash in a log line would let its reader attack the password offline.
impl Debug for PasswordHash {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordHash(<redacted>)")
    }
}

impl PasswordHash {
    pub fn new(phc: String) -> Self {
        Self(phc)
    }
}

impl AsRef<str> for PasswordHash {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::PasswordHash;

    #[test]
    fn debug_does_not_reveal_the_hash() {
        let hash = PasswordHash::new("$argon2id$v=19$secret".to_string());
        assert!(!format!("{hash:?}").contains("argon2id"));
        assert_eq!(hash.as_ref(), "$argon2id$v=19$secret");
    }
}
