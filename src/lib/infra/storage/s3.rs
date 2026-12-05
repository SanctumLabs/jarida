use crate::infra::storage::client::{ObjectMeta, ObjectStorage, PresignedRequest};
use crate::infra::storage::error::ObjectStorageError;
use aws_sdk_s3::config::{
    BehaviorVersion, Credentials, Region, RequestChecksumCalculation, ResponseChecksumValidation,
};
use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata};
use aws_sdk_s3::presigning::PresigningConfig;
use secrecy::{ExposeSecret, SecretString};
use std::fmt;
use std::time::Duration;

/// How to reach one bucket of an S3-compatible store.
#[derive(Clone)]
pub struct S3Config {
    /// The store's URL; `None` means AWS S3 in `region`.
    pub endpoint: Option<String>,
    pub region: String,
    pub bucket: String,
    /// Address the bucket in the path (`/bucket/key`) instead of the host, as Ministack and other
    /// self-hosted stores need.
    pub force_path_style: bool,
    pub access_key_id: SecretString,
    pub secret_access_key: SecretString,
}

const REDACTED: &str = "[REDACTED]";

impl fmt::Debug for S3Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("force_path_style", &self.force_path_style)
            .field("access_key_id", &REDACTED)
            .field("secret_access_key", &REDACTED)
            .finish()
    }
}

/// [`ObjectStorage`] over the AWS SDK, for AWS S3, Ministack and other S3-compatible stores.
#[derive(Clone)]
pub struct S3ObjectStorage {
    client: aws_sdk_s3::Client,
    bucket: String,
}

impl fmt::Debug for S3ObjectStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3ObjectStorage")
            .field("bucket", &self.bucket)
            .field("credentials", &REDACTED)
            .finish_non_exhaustive()
    }
}

impl S3ObjectStorage {
    pub fn new(config: S3Config) -> Self {
        let credentials = Credentials::new(
            config.access_key_id.expose_secret(),
            config.secret_access_key.expose_secret(),
            None,
            None,
            "jarida-static",
        );
        let mut builder = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(config.region))
            .force_path_style(config.force_path_style)
            .credentials_provider(credentials)
            // Checksums only when an operation requires them, so a presigned PUT signs the
            // headers we declare and no extra checksum headers the uploader would have to send.
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired);
        if let Some(endpoint) = config.endpoint {
            builder = builder.endpoint_url(endpoint);
        }
        Self {
            client: aws_sdk_s3::Client::from_conf(builder.build()),
            bucket: config.bucket,
        }
    }
}

/// Maps any SDK error to a message. The SDK never puts credentials in its errors.
fn failure<E>(action: &str, error: &E) -> ObjectStorageError
where
    E: std::error::Error + 'static,
{
    ObjectStorageError::new(format!("{action} failed: {}", DisplayErrorContext(error)))
}

impl ObjectStorage for S3ObjectStorage {
    async fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        content_length: u64,
        expires_in: Duration,
    ) -> Result<PresignedRequest, ObjectStorageError> {
        let length = i64::try_from(content_length)
            .map_err(|_| ObjectStorageError::new("content length is too large"))?;
        let presigning = PresigningConfig::expires_in(expires_in)
            .map_err(|e| ObjectStorageError::new(format!("invalid upload expiry: {e}")))?;
        let request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .content_length(length)
            // Signed, so the client must send it: the store refuses the PUT once an object
            // exists under the key, and each upload URL works exactly once.
            .if_none_match("*")
            .presigned(presigning)
            .await
            .map_err(|e| failure("presigning the upload", &e))?;
        Ok(PresignedRequest {
            url: request.uri().to_string(),
            method: request.method().to_string(),
            headers: request
                .headers()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        })
    }

    async fn head(&self, key: &str) -> Result<Option<ObjectMeta>, ObjectStorageError> {
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
        {
            Ok(output) => {
                let size_bytes = output
                    .content_length()
                    .and_then(|length| u64::try_from(length).ok())
                    .ok_or_else(|| {
                        ObjectStorageError::new(
                            "the store reported a missing or negative object size",
                        )
                    })?;
                Ok(Some(ObjectMeta {
                    size_bytes,
                    content_type: output.content_type().map(str::to_string),
                }))
            }
            Err(e) if e.as_service_error().is_some_and(|s| s.is_not_found()) => Ok(None),
            Err(e) => Err(failure("reading object metadata", &e)),
        }
    }

    async fn read_prefix(&self, key: &str, bytes: u64) -> Result<Vec<u8>, ObjectStorageError> {
        if bytes == 0 {
            return Ok(Vec::new());
        }
        let range = format!("bytes=0-{}", bytes - 1);
        match self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .range(range)
            .send()
            .await
        {
            Ok(output) => output
                .body
                .collect()
                .await
                .map(|data| {
                    let mut body = data.into_bytes().to_vec();
                    // A store that ignores `Range` sends the whole object.
                    body.truncate(usize::try_from(bytes).unwrap_or(usize::MAX));
                    body
                })
                .map_err(|e| failure("reading the object", &e)),
            // A range over an empty object is unsatisfiable; the prefix is empty.
            Err(e) if e.as_service_error().and_then(|s| s.code()) == Some("InvalidRange") => {
                Ok(Vec::new())
            }
            Err(e) => Err(failure("reading the object", &e)),
        }
    }

    async fn delete(&self, key: &str) -> Result<(), ObjectStorageError> {
        // S3 answers 204 for a missing key, so this needs no special case.
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| failure("deleting the object", &e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_credentials() {
        let config = S3Config {
            endpoint: Some("http://127.0.0.1:9000".into()),
            region: "us-east-1".into(),
            bucket: "media".into(),
            force_path_style: true,
            access_key_id: SecretString::from("AKIA-visible-id"),
            secret_access_key: SecretString::from("very-secret-key"),
        };
        let storage = S3ObjectStorage::new(config.clone());

        for shown in [format!("{config:?}"), format!("{storage:?}")] {
            assert!(!shown.contains("AKIA-visible-id"), "{shown}");
            assert!(!shown.contains("very-secret-key"), "{shown}");
        }
    }
}
