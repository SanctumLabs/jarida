use super::environment::Environment;
use anyhow::bail;
use reqwest::Url;
use secrecy::{ExposeSecret, SecretString};

const MIN_SECRET_BYTES: usize = 32;

/// Returns `secret`, or an error naming `setting` when it is shorter than 32 bytes.
pub(super) fn validate_secret(
    setting: &str,
    secret: &SecretString,
) -> anyhow::Result<SecretString> {
    if secret.expose_secret().len() < MIN_SECRET_BYTES {
        bail!("{setting} must be at least {MIN_SECRET_BYTES} bytes");
    }
    Ok(secret.clone())
}

/// Returns `url`, or an error naming `setting` when it is not an absolute `http` or `https` URL,
/// or has a fragment, which would swallow the token appended after it. In production it must also
/// be `https`, because the token is a long-lived bearer credential that `http` would send in the
/// clear. `example` appears in the error for a URL that does not parse.
pub(super) fn validate_token_url(
    environment: Environment,
    setting: &str,
    url: &str,
    example: &str,
) -> anyhow::Result<String> {
    let expected = format!("{setting} must be an absolute http or https URL");
    let parsed = match Url::parse(url) {
        Ok(parsed) => parsed,
        Err(e) => bail!("{expected}, such as {example}: {e}"),
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("{expected}, not {}", parsed.scheme());
    }
    if environment == Environment::Production && parsed.scheme() != "https" {
        bail!("{setting} must use https in production");
    }
    if parsed.fragment().is_some() {
        bail!("{setting} must not have a fragment: the token is appended as a query parameter");
    }
    Ok(url.to_string())
}
