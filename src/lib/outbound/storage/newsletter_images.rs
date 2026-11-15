//! Newsletter Images held in S3-compatible object storage.

use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::ports::newsletter_images::{
    ImageInspection, ImageUpload, NewsletterImagesPort,
};
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::image_size::ImageSize;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::infra::clients::object_storage::client::ObjectStorage;
use anyhow::Context;
use chrono::{TimeDelta, Utc};

/// Enough leading bytes to tell PNG, JPEG and WebP apart.
const MAGIC_PREFIX_BYTES: u64 = 12;

/// `NewsletterImagesPort` on top of an `ObjectStorage`.
#[derive(Debug, Clone)]
pub struct ObjectStorageNewsletterImages<O: ObjectStorage> {
    storage: O,
    cdn_base_url: String,
    upload_expiry: TimeDelta,
}

impl<O: ObjectStorage> ObjectStorageNewsletterImages<O> {
    pub fn new(storage: O, cdn_base_url: String, upload_expiry: TimeDelta) -> Self {
        Self {
            storage,
            cdn_base_url,
            upload_expiry,
        }
    }
}

impl<O: ObjectStorage> NewsletterImagesPort for ObjectStorageNewsletterImages<O> {
    async fn issue_upload(
        &self,
        newsletter: &NewsletterId,
        kind: ImageKind,
        content_type: ImageContentType,
        size: ImageSize,
    ) -> Result<ImageUpload, anyhow::Error> {
        let object_key = ObjectKey::new(format!(
            "newsletters/{}/{}/{}",
            newsletter.as_uuid(),
            kind.as_str(),
            uuid::Uuid::new_v4().hyphenated()
        ))?;
        let expires_in = self
            .upload_expiry
            .to_std()
            .context("the upload expiry must not be negative")?;
        let presigned = self
            .storage
            .presign_put(
                object_key.as_ref(),
                content_type.as_str(),
                size.bytes(),
                expires_in,
            )
            .await?;
        Ok(ImageUpload {
            object_key,
            url: presigned.url,
            method: presigned.method,
            headers: presigned.headers,
            expires_at: Utc::now() + self.upload_expiry,
        })
    }

    async fn inspect(
        &self,
        key: &ObjectKey,
        kind: ImageKind,
    ) -> Result<ImageInspection, anyhow::Error> {
        let Some(meta) = self.storage.head(key.as_ref()).await? else {
            return Ok(ImageInspection::Missing);
        };
        // Size first, from the stored object itself; the bytes are not read for an oversized one.
        if meta.size_bytes > kind.max_bytes() {
            return Ok(ImageInspection::TooLarge);
        }
        if meta.size_bytes == 0 {
            return Ok(ImageInspection::NotAnImage);
        }
        // The type comes from the leading bytes, never from a stored content type.
        let prefix = self
            .storage
            .read_prefix(key.as_ref(), MAGIC_PREFIX_BYTES)
            .await?;
        Ok(match ImageContentType::from_magic_bytes(&prefix) {
            Some(content_type) => ImageInspection::Valid {
                content_type,
                size_bytes: meta.size_bytes,
            },
            None => ImageInspection::NotAnImage,
        })
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), anyhow::Error> {
        Ok(self.storage.delete(key.as_ref()).await?)
    }

    fn public_url(&self, key: &ObjectKey) -> String {
        format!(
            "{}/{}",
            self.cdn_base_url.trim_end_matches('/'),
            key.as_ref()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::ObjectStorageNewsletterImages;
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::ports::newsletter_images::NewsletterImagesPort;
    use crate::domain::newsletter::values::image_content_type::ImageContentType;
    use crate::domain::newsletter::values::image_kind::ImageKind;
    use crate::domain::newsletter::values::image_size::ImageSize;
    use crate::domain::newsletter::values::object_key::ObjectKey;
    use crate::infra::clients::object_storage::client::{
        ObjectMeta, ObjectStorage, PresignedRequest,
    };
    use crate::infra::clients::object_storage::error::ObjectStorageError;
    use chrono::TimeDelta;
    use std::time::Duration;

    /// Signs without a network: only the key and expiry matter to these tests.
    #[derive(Clone)]
    struct SigningOnly;

    impl ObjectStorage for SigningOnly {
        async fn presign_put(
            &self,
            key: &str,
            _content_type: &str,
            _content_length: u64,
            _expires_in: Duration,
        ) -> Result<PresignedRequest, ObjectStorageError> {
            Ok(PresignedRequest {
                url: format!("https://storage.test/{key}"),
                method: "PUT".to_string(),
                headers: vec![],
            })
        }
        async fn head(&self, _key: &str) -> Result<Option<ObjectMeta>, ObjectStorageError> {
            unreachable!()
        }
        async fn read_prefix(
            &self,
            _key: &str,
            _bytes: u64,
        ) -> Result<Vec<u8>, ObjectStorageError> {
            unreachable!()
        }
        async fn delete(&self, _key: &str) -> Result<(), ObjectStorageError> {
            unreachable!()
        }
    }

    fn images(cdn: &str) -> ObjectStorageNewsletterImages<SigningOnly> {
        ObjectStorageNewsletterImages::new(SigningOnly, cdn.to_string(), TimeDelta::minutes(15))
    }

    #[tokio::test]
    async fn keys_follow_the_layout() {
        let images = images("https://cdn.test");
        let newsletter = NewsletterId::new();
        let size = ImageSize::new(ImageKind::Icon, 10).unwrap();

        let first = images
            .issue_upload(&newsletter, ImageKind::Icon, ImageContentType::Png, size)
            .await
            .unwrap();
        let second = images
            .issue_upload(&newsletter, ImageKind::Banner, ImageContentType::Png, size)
            .await
            .unwrap();

        let key = first.object_key.as_ref();
        let prefix = format!("newsletters/{}/icon/", newsletter.as_uuid());
        let last = key.strip_prefix(&prefix).expect("key has the layout");
        let parsed = uuid::Uuid::parse_str(last).unwrap();
        assert_eq!(parsed.hyphenated().to_string(), last);
        assert!(
            second
                .object_key
                .as_ref()
                .starts_with(&format!("newsletters/{}/banner/", newsletter.as_uuid()))
        );
        assert_ne!(first.object_key, second.object_key);
    }

    #[test]
    fn public_urls_join_the_cdn_base_url() {
        let key = ObjectKey::new("newsletters/a/icon/b".to_string()).unwrap();
        for base in ["https://cdn.test", "https://cdn.test/"] {
            assert_eq!(
                images(base).public_url(&key),
                "https://cdn.test/newsletters/a/icon/b"
            );
        }
    }
}
