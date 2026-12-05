use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::rendition::{Rendition, RenditionTooLarge};

/// Turns an Issue Body (Markdown) into the HTML and plain text every Issue Email carries.
///
/// The HTML MUST be safe to send: no raw HTML from the Body, no scripts, styles or event
/// handlers, and links and images only to `https:` (links also `mailto:`).
pub trait IssueRendererPort: Send + Sync + Clone + 'static {
    /// # Errors
    ///
    /// [RenditionTooLarge] when the HTML would not fit in an email.
    fn render(&self, body: &IssueBody) -> Result<Rendition, RenditionTooLarge>;
}
