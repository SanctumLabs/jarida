use thiserror::Error;

const MAX_CHARACTERS: usize = 2048;

/// A Publisher's website: an absolute http or https URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Website(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WebsiteError {
    #[error("website must not be empty")]
    Empty,

    #[error("website must be at most {max} characters long")]
    TooLong { max: usize },

    #[error("website must be an absolute http or https URL")]
    NotHttp,

    #[error("website must name a host")]
    MissingHost,

    #[error("website must not contain whitespace or control characters")]
    Whitespace,
}

impl Website {
    /// Surrounding whitespace is dropped. What remains must start with `http://` or `https://`
    /// (any letter case), name a host, and hold no whitespace or control character. This is a
    /// minimal check, not a full URL parse: the domain does not depend on a URL crate.
    pub fn new(raw: &str) -> Result<Self, WebsiteError> {
        let url = raw.trim();
        if url.is_empty() {
            return Err(WebsiteError::Empty);
        }
        if url.chars().count() > MAX_CHARACTERS {
            return Err(WebsiteError::TooLong {
                max: MAX_CHARACTERS,
            });
        }
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(WebsiteError::Whitespace);
        }
        let rest = strip_scheme(url).ok_or(WebsiteError::NotHttp)?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = authority.rsplit('@').next().unwrap_or_default();
        let host_name = if host.starts_with('[') {
            host.split(']').next().unwrap_or_default()
        } else {
            host.split(':').next().unwrap_or_default()
        };
        if host_name.is_empty() {
            return Err(WebsiteError::MissingHost);
        }
        Ok(Self(url.to_string()))
    }
}

fn strip_scheme(url: &str) -> Option<&str> {
    for scheme in ["https://", "http://"] {
        if url.len() >= scheme.len() && url[..scheme.len()].eq_ignore_ascii_case(scheme) {
            return Some(&url[scheme.len()..]);
        }
    }
    None
}

impl AsRef<str> for Website {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Website, WebsiteError};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn absolute_http_and_https_urls_are_allowed() {
        for url in [
            "http://example.com",
            "https://example.com/about?x=1#top",
            "HTTPS://Example.com:8080/",
        ] {
            assert_ok!(Website::new(url));
        }
    }

    #[test]
    fn other_schemes_are_refused() {
        for url in [
            "ftp://example.com",
            "javascript:alert(1)",
            "mailto:a@example.com",
        ] {
            assert_err_eq!(Website::new(url), WebsiteError::NotHttp);
        }
    }

    #[test]
    fn relative_urls_are_refused() {
        for url in [
            "example.com",
            "/about",
            "//example.com",
            "www.example.com/x",
        ] {
            assert_err_eq!(Website::new(url), WebsiteError::NotHttp);
        }
    }

    #[test]
    fn a_missing_host_is_refused() {
        for url in ["https://", "http:///path", "https://:80/"] {
            assert_err_eq!(Website::new(url), WebsiteError::MissingHost);
        }
    }

    #[test]
    fn whitespace_inside_is_refused() {
        assert_err_eq!(
            Website::new("https://exa mple.com"),
            WebsiteError::Whitespace
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(Website::new("  "), WebsiteError::Empty);
    }

    #[test]
    fn over_2048_characters_is_refused() {
        let url = format!("https://example.com/{}", "a".repeat(2048));
        assert_err_eq!(Website::new(&url), WebsiteError::TooLong { max: 2048 });
    }

    #[test]
    fn surrounding_whitespace_is_dropped() {
        assert_eq!(
            Website::new(" https://example.com ").unwrap().as_ref(),
            "https://example.com"
        );
    }
}
