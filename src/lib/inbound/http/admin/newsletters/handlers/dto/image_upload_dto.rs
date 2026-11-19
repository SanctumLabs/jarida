use crate::domain::newsletter::ports::newsletter_images::ImageUpload;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeMap;

/// The request a client makes to object storage to upload an image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageUploadResponseDto {
    object_key: String,
    url: String,
    method: String,
    headers: BTreeMap<String, String>,
    expires_at: DateTime<Utc>,
}

impl From<&ImageUpload> for ImageUploadResponseDto {
    fn from(upload: &ImageUpload) -> Self {
        Self {
            object_key: upload.object_key.as_ref().to_string(),
            url: upload.url.clone(),
            method: upload.method.clone(),
            headers: upload.headers.iter().cloned().collect(),
            expires_at: upload.expires_at,
        }
    }
}
