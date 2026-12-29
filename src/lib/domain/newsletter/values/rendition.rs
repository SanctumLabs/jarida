use thiserror::Error;

/// Where Gmail clips a message's HTML: about 102 KB.
pub const CLIP_THRESHOLD_BYTES: usize = 102 * 1024;

/// What every Issue Email adds to its Rendition's HTML at most: the footer, with the Postal
/// Address and the Unsubscribe link. The email adapter's tests hold its worst case under this.
pub const FOOTER_RESERVE_BYTES: usize = 6 * 1024;

/// The most bytes a Rendition's HTML may hold, so the HTML plus its footer stays under
/// [CLIP_THRESHOLD_BYTES]: a larger Issue is refused at Send instead of arriving with its
/// footer (and its Unsubscribe link) clipped.
pub const MAX_RENDITION_HTML_BYTES: usize = CLIP_THRESHOLD_BYTES - FOOTER_RESERVE_BYTES;

/// An Issue as every Issue Email carries it: HTML and plain text, made from its Body once, at
/// Send, and never again, so a later change to rendering never alters an Issue already sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendition {
    html: String,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "the issue renders to {0} bytes of HTML; at most {MAX_RENDITION_HTML_BYTES} fit in an email"
)]
pub struct RenditionTooLarge(pub usize);

impl Rendition {
    /// `html` must already be sanitised: this checks only its size.
    pub fn new(html: String, text: String) -> Result<Self, RenditionTooLarge> {
        if html.len() > MAX_RENDITION_HTML_BYTES {
            return Err(RenditionTooLarge(html.len()));
        }
        Ok(Self { html, text })
    }

    pub fn html(&self) -> &str {
        &self.html
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_RENDITION_HTML_BYTES, Rendition, RenditionTooLarge};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn html_up_to_the_limit_fits() {
        assert_ok!(Rendition::new(
            "a".repeat(MAX_RENDITION_HTML_BYTES),
            "a".into()
        ));
        assert_err_eq!(
            Rendition::new("a".repeat(MAX_RENDITION_HTML_BYTES + 1), "a".into()),
            RenditionTooLarge(MAX_RENDITION_HTML_BYTES + 1)
        );
    }
}
