use thiserror::Error;

const PNG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG: [u8; 3] = [0xFF, 0xD8, 0xFF];

/// The formats a Newsletter Image may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImageContentType {
    Png,
    Jpeg,
    Webp,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not an accepted image type; expected image/png, image/jpeg or image/webp")]
pub struct ImageContentTypeError(String);

impl ImageContentType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ImageContentType::Png => "image/png",
            ImageContentType::Jpeg => "image/jpeg",
            ImageContentType::Webp => "image/webp",
        }
    }

    /// The type the leading bytes of a file say it is, if it is one of the accepted ones.
    pub fn from_magic_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&PNG) {
            Some(Self::Png)
        } else if bytes.starts_with(&JPEG) {
            Some(Self::Jpeg)
        } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }
}

impl TryFrom<&str> for ImageContentType {
    type Error = ImageContentTypeError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "image/png" => Ok(Self::Png),
            "image/jpeg" => Ok(Self::Jpeg),
            "image/webp" => Ok(Self::Webp),
            other => Err(ImageContentTypeError(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ImageContentType;
    use claims::assert_err;

    #[test]
    fn only_png_jpeg_and_webp_are_accepted() {
        for kind in [
            ImageContentType::Png,
            ImageContentType::Jpeg,
            ImageContentType::Webp,
        ] {
            assert_eq!(ImageContentType::try_from(kind.as_str()).unwrap(), kind);
        }
        for other in ["image/gif", "image/svg+xml", "text/html", "IMAGE/PNG", ""] {
            assert_err!(ImageContentType::try_from(other));
        }
    }

    #[test]
    fn magic_bytes_identify_each_type() {
        assert_eq!(
            ImageContentType::from_magic_bytes(&[
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0
            ]),
            Some(ImageContentType::Png)
        );
        assert_eq!(
            ImageContentType::from_magic_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some(ImageContentType::Jpeg)
        );
        assert_eq!(
            ImageContentType::from_magic_bytes(b"RIFF\x24\x00\x00\x00WEBPVP8 "),
            Some(ImageContentType::Webp)
        );
    }

    #[test]
    fn html_is_not_an_image() {
        assert_eq!(
            ImageContentType::from_magic_bytes(b"<!doctype html><html></html>"),
            None
        );
        assert_eq!(
            ImageContentType::from_magic_bytes(b"RIFF\x24\x00\x00\x00WAVEfmt "),
            None
        );
        assert_eq!(
            ImageContentType::from_magic_bytes(&[0x89, 0x50, 0x4E]),
            None
        );
        assert_eq!(ImageContentType::from_magic_bytes(&[]), None);
    }
}
