use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::image_size::ImageSize;
use crate::domain::newsletter::values::object_key::ObjectKey;
use chrono::{DateTime, Utc};

/// How a client uploads one Newsletter Image: a request it makes straight to object storage.
///
/// The request is pre-signed for exactly the declared content type and size, and works only while
/// nothing is stored under the key, so the client must send `headers` as given, and each upload
/// works once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageUpload {
    pub object_key: ObjectKey,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub expires_at: DateTime<Utc>,
}

/// What object storage holds under a key, judged as a Newsletter Image of some kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageInspection {
    /// Nothing is stored under the key.
    Missing,
    /// The object is larger than the kind allows.
    TooLarge,
    /// The object's leading bytes are not those of a PNG, JPEG or WebP image.
    NotAnImage,
    Valid {
        /// The type the leading bytes say the image is.
        content_type: ImageContentType,
        size_bytes: u64,
    },
}

/// `NewsletterImagesPort` represents the object storage that holds Newsletter Images.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait NewsletterImagesPort: Send + Sync + Clone + 'static {
    /// Asynchronously issue a pre-signed upload for a new object of `kind` for the Newsletter,
    /// under a key `newsletters/<newsletter id>/<icon|banner>/<uuid>` that is never reused. The
    /// request is signed for `content_type` and `size`.
    fn issue_upload(
        &self,
        newsletter: &NewsletterId,
        kind: ImageKind,
        content_type: ImageContentType,
        size: ImageSize,
    ) -> impl Future<Output = Result<ImageUpload, anyhow::Error>> + Send;

    /// Asynchronously look at the object under `key`: its size against `kind.max_bytes()`, and its
    /// type by its leading bytes, never by what the uploader declared.
    fn inspect(
        &self,
        key: &ObjectKey,
        kind: ImageKind,
    ) -> impl Future<Output = Result<ImageInspection, anyhow::Error>> + Send;

    /// Asynchronously delete the object under `key`. Deleting what is not there succeeds.
    fn delete(&self, key: &ObjectKey) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// The public URL of the object under `key`.
    fn public_url(&self, key: &ObjectKey) -> String;
}
