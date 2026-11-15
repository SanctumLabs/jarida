use crate::domain::newsletter::values::image_kind::ImageKind;
use thiserror::Error;

/// The size of an uploaded Newsletter Image: at least one byte, at most what its kind allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageSize(u64);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImageSizeError {
    #[error("an image must not be empty")]
    Empty,

    #[error("{bytes} bytes is over the {max} byte limit")]
    TooLarge { bytes: u64, max: u64 },
}

impl ImageSize {
    pub fn new(kind: ImageKind, bytes: u64) -> Result<Self, ImageSizeError> {
        if bytes == 0 {
            return Err(ImageSizeError::Empty);
        }
        let max = kind.max_bytes();
        if bytes > max {
            return Err(ImageSizeError::TooLarge { bytes, max });
        }
        Ok(Self(bytes))
    }

    pub fn bytes(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{ImageSize, ImageSizeError};
    use crate::domain::newsletter::values::image_kind::ImageKind;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn an_icon_over_one_mebibyte_is_refused() {
        assert_ok!(ImageSize::new(ImageKind::Icon, 1_048_576));
        assert_err_eq!(
            ImageSize::new(ImageKind::Icon, 1_048_577),
            ImageSizeError::TooLarge {
                bytes: 1_048_577,
                max: 1_048_576
            }
        );
    }

    #[test]
    fn a_banner_of_five_mebibytes_is_allowed() {
        let size = assert_ok!(ImageSize::new(ImageKind::Banner, 5 * 1_048_576));
        assert_eq!(size.bytes(), 5_242_880);
        assert_err_eq!(
            ImageSize::new(ImageKind::Banner, 5_242_881),
            ImageSizeError::TooLarge {
                bytes: 5_242_881,
                max: 5_242_880
            }
        );
    }

    #[test]
    fn zero_bytes_is_refused() {
        assert_err_eq!(ImageSize::new(ImageKind::Icon, 0), ImageSizeError::Empty);
    }
}
