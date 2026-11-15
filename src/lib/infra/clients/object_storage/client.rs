use crate::infra::clients::object_storage::error::ObjectStorageError;
use std::future::Future;
use std::time::Duration;

/// A request the caller's client sends to the store, signed in advance.
///
/// The caller must send exactly `headers` with `method` to `url`; the store rejects a request
/// whose signed headers differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
}

/// What the store knows about an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMeta {
    pub size_bytes: u64,
    pub content_type: Option<String>,
}

/// An S3-compatible object store holding one bucket.
pub trait ObjectStorage: Send + Sync + Clone + 'static {
    /// Signs a `PUT` of `key` that the store accepts only with this `content_type` and
    /// exactly `content_length` bytes, until `expires_in` has passed, and only while no object
    /// exists under `key` (`If-None-Match: *`), so the request works at most once.
    fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        content_length: u64,
        expires_in: Duration,
    ) -> impl Future<Output = Result<PresignedRequest, ObjectStorageError>> + Send;

    /// Returns the object's metadata, or `None` when the key does not exist.
    ///
    /// On AWS the credentials' IAM policy needs `s3:ListBucket`; without it a missing key comes
    /// back as a 403 error rather than `None`.
    fn head(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<ObjectMeta>, ObjectStorageError>> + Send;

    /// Returns the first `bytes` bytes of the object, or all of it when it is shorter.
    /// A missing key is an error.
    fn read_prefix(
        &self,
        key: &str,
        bytes: u64,
    ) -> impl Future<Output = Result<Vec<u8>, ObjectStorageError>> + Send;

    /// Deletes the object. Deleting a key that does not exist succeeds.
    fn delete(&self, key: &str) -> impl Future<Output = Result<(), ObjectStorageError>> + Send;
}
