use anyhow::bail;
use reqwest::Url;
use secrecy::SecretString;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Where uploaded images live: an S3-compatible bucket and the public address it is served from.
#[derive(Debug, Deserialize, Clone)]
pub struct StorageSettings {
    /// The store's URL. Leave it out for AWS S3; set it for Ministack and other S3-compatible stores.
    pub endpoint: Option<String>,
    pub region: String,
    pub bucket: String,
    /// Address the bucket in the path instead of the host, as Ministack and MinIO need.
    pub force_path_style: bool,
    /// Has no default: local.yaml and docker.yaml carry development credentials, and production
    /// sets `APP_STORAGE__ACCESS_KEY_ID`.
    pub access_key_id: SecretString,
    /// Has no default; production sets `APP_STORAGE__SECRET_ACCESS_KEY`.
    pub secret_access_key: SecretString,
    /// The public address stored objects are served from; an object's URL is this, a `/`, and its
    /// key. Production sets `APP_STORAGE__CDN_BASE_URL`.
    pub cdn_base_url: String,
    /// How long a pre-signed upload stays valid.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub upload_expiry_minutes: u32,
}

impl StorageSettings {
    /// Returns `cdn_base_url` without its trailing `/`, or an error when it is not an absolute
    /// `http` or `https` URL, or has a fragment, which would swallow the key appended after it.
    pub fn validated_cdn_base_url(&self) -> anyhow::Result<String> {
        const EXPECTED: &str = "storage.cdn_base_url must be an absolute http or https URL";
        let url = match Url::parse(&self.cdn_base_url) {
            Ok(url) => url,
            Err(e) => bail!("{EXPECTED}, such as https://cdn.example.com/media: {e}"),
        };
        if !matches!(url.scheme(), "http" | "https") {
            bail!("{EXPECTED}, not {}", url.scheme());
        }
        if url.query().is_some() {
            bail!(
                "storage.cdn_base_url must not have a query string: the object key is appended to it"
            );
        }
        if url.fragment().is_some() {
            bail!(
                "storage.cdn_base_url must not have a fragment: the object key is appended to it"
            );
        }
        Ok(self.cdn_base_url.trim_end_matches('/').to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(cdn_base_url: &str) -> StorageSettings {
        StorageSettings {
            endpoint: None,
            region: "us-east-1".into(),
            bucket: "media".into(),
            force_path_style: false,
            access_key_id: SecretString::from("id"),
            secret_access_key: SecretString::from("secret"),
            cdn_base_url: cdn_base_url.into(),
            upload_expiry_minutes: 15,
        }
    }

    #[test]
    fn cdn_base_url_must_be_absolute_without_fragment() {
        for bad in [
            "",
            "cdn.example.com",
            "/media",
            "ftp://cdn.example.com",
            "https://cdn.example.com/#x",
            "https://cdn.example.com/media?v=1",
        ] {
            assert!(settings(bad).validated_cdn_base_url().is_err(), "{bad}");
        }
        assert_eq!(
            settings("https://cdn.example.com/media")
                .validated_cdn_base_url()
                .unwrap(),
            "https://cdn.example.com/media"
        );
    }

    #[test]
    fn the_trailing_slash_is_trimmed() {
        assert_eq!(
            settings("http://127.0.0.1:9000/jarida-media/")
                .validated_cdn_base_url()
                .unwrap(),
            "http://127.0.0.1:9000/jarida-media"
        );
    }
}
