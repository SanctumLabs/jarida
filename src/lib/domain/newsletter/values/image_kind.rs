use thiserror::Error;

/// Which Newsletter Image: the Icon or the Banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImageKind {
    Icon,
    Banner,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not an image kind; expected icon or banner")]
pub struct ImageKindError(String);

impl ImageKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ImageKind::Icon => "icon",
            ImageKind::Banner => "banner",
        }
    }

    /// The largest image of this kind, in bytes.
    pub fn max_bytes(&self) -> u64 {
        match self {
            ImageKind::Icon => 1_048_576,
            ImageKind::Banner => 5_242_880,
        }
    }
}

impl TryFrom<&str> for ImageKind {
    type Error = ImageKindError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "icon" => Ok(Self::Icon),
            "banner" => Ok(Self::Banner),
            other => Err(ImageKindError(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ImageKind;
    use claims::assert_err;

    #[test]
    fn round_trips_through_its_string_form() {
        for kind in [ImageKind::Icon, ImageKind::Banner] {
            assert_eq!(ImageKind::try_from(kind.as_str()).unwrap(), kind);
        }
        assert_err!(ImageKind::try_from("logo"));
    }

    #[test]
    fn each_kind_has_its_own_size_limit() {
        assert_eq!(ImageKind::Icon.max_bytes(), 1_048_576);
        assert_eq!(ImageKind::Banner.max_bytes(), 5_242_880);
    }
}
