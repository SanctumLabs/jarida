use crate::domain::newsletter::values::image_content_type::{
    ImageContentType, ImageContentTypeError,
};
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::image_size::{ImageSize, ImageSizeError};
use serde::Deserialize;
use thiserror::Error;

/// The body of an image upload to start: what the client is about to upload.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StartImageUploadRequestDto {
    content_type: String,
    size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseStartImageUploadHttpRequestError {
    #[error(transparent)]
    ContentType(#[from] ImageContentTypeError),

    #[error(transparent)]
    Size(#[from] ImageSizeError),
}

impl StartImageUploadRequestDto {
    /// The content type and the size, checked against what `kind` allows.
    pub fn try_into_domain(
        &self,
        kind: ImageKind,
    ) -> Result<(ImageContentType, ImageSize), ParseStartImageUploadHttpRequestError> {
        Ok((
            ImageContentType::try_from(self.content_type.as_str())?,
            ImageSize::new(kind, self.size_bytes)?,
        ))
    }
}
