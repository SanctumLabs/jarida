use secrecy::SecretString;
use std::fmt;

/// How a request authenticates itself.
#[derive(Clone)]
pub enum Auth {
    None,
    Bearer(SecretString),
    Basic {
        username: String,
        password: SecretString,
    },
    Header {
        name: String,
        value: SecretString,
    },
}

const REDACTED: &str = "[REDACTED]";

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Bearer(_) => f.debug_tuple("Bearer").field(&REDACTED).finish(),
            Self::Basic { username, .. } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &REDACTED)
                .finish(),
            Self::Header { name, .. } => f
                .debug_struct("Header")
                .field("name", name)
                .field("value", &REDACTED)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_secrets() {
        let secret = || SecretString::from("s3cret");
        let cases = [
            Auth::Bearer(secret()),
            Auth::Basic {
                username: "user".into(),
                password: secret(),
            },
            Auth::Header {
                name: "X-Api-Key".into(),
                value: secret(),
            },
        ];
        for auth in cases {
            assert!(!format!("{auth:?}").contains("s3cret"));
        }
    }
}
