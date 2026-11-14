use sha2::{Digest, Sha256};
use std::fmt::Write;

/// The SHA-256 digest of an opaque token (an Invite Token or a Refresh Token), as 64 lowercase
/// hexadecimal characters: the form in which the token is stored and looked up.
///
/// The tokens carry 244 random bits, so a fast hash is enough; argon2 is for passwords.
pub(crate) fn digest(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            // Writing to a String cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[cfg(test)]
mod tests {
    use super::digest;

    #[test]
    fn digests_are_sha256_in_lowercase_hex() {
        // FIPS 180-2 test vector.
        assert_eq!(
            digest("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn digests_differ_from_the_token() {
        let raw = "0123456789abcdef".repeat(4);
        let hashed = digest(&raw);
        assert_eq!(hashed.len(), 64);
        assert_ne!(hashed, raw);
    }
}
