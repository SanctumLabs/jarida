//! Renders an Issue Body from Markdown with `pulldown-cmark`, and sanitises the HTML with
//! `ammonia`.
//!
//! Raw HTML in the Body is dropped before rendering, and the result is sanitised again against
//! a small allow-list, so nothing a Publisher writes can put a script, a style, a tracking pixel
//! over `http:` or a `javascript:` link into an email.

use std::collections::HashSet;

use ammonia::Builder;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

use crate::domain::newsletter::ports::issue_renderer::IssueRendererPort;
use crate::domain::newsletter::values::issue_body::IssueBody;
use crate::domain::newsletter::values::rendition::{Rendition, RenditionTooLarge};

const TAGS: [&str; 26] = [
    "a",
    "blockquote",
    "br",
    "code",
    "del",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "img",
    "li",
    "ol",
    "p",
    "pre",
    "strong",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
];

#[derive(Debug, Clone, Default)]
pub struct MarkdownRenderer;

impl MarkdownRenderer {
    pub fn new() -> Self {
        Self
    }

    fn options() -> Options {
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH
    }

    /// The Body's events with every piece of raw HTML removed.
    fn events(body: &str) -> impl Iterator<Item = Event<'_>> {
        Parser::new_ext(body, Self::options())
            .filter(|event| !matches!(event, Event::Html(_) | Event::InlineHtml(_)))
    }

    fn html(body: &str) -> String {
        let mut unsafe_html = String::with_capacity(body.len() * 2);
        html::push_html(&mut unsafe_html, Self::events(body));
        Builder::default()
            .tags(HashSet::from(TAGS))
            .tag_attributes(
                [
                    ("a", HashSet::from(["href", "title"])),
                    ("img", HashSet::from(["src", "alt", "title"])),
                    ("th", HashSet::from(["align"])),
                    ("td", HashSet::from(["align"])),
                ]
                .into(),
            )
            .generic_attributes(HashSet::new())
            .url_schemes(HashSet::from(["https", "mailto"]))
            .url_relative(ammonia::UrlRelative::Deny)
            .link_rel(Some("noopener noreferrer"))
            .clean(&unsafe_html)
            .to_string()
    }

    /// Plain text for mail clients that do not show HTML: the words, with each link's target
    /// after its text.
    fn text(body: &str) -> String {
        let mut text = String::with_capacity(body.len());
        let mut targets: Vec<String> = Vec::new();
        for event in Self::events(body) {
            match event {
                Event::Text(t) | Event::Code(t) => text.push_str(&t),
                Event::SoftBreak | Event::HardBreak => text.push('\n'),
                Event::Rule => text.push_str("\n---\n\n"),
                Event::Start(Tag::Item) => text.push_str("- "),
                Event::Start(Tag::Link { dest_url, .. })
                | Event::Start(Tag::Image { dest_url, .. }) => {
                    targets.push(dest_url.to_string());
                }
                Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => {
                    if let Some(target) = targets.pop()
                        && (target.starts_with("https:") || target.starts_with("mailto:"))
                    {
                        text.push_str(&format!(" ({target})"));
                    }
                }
                Event::End(
                    TagEnd::Paragraph
                    | TagEnd::Heading(_)
                    | TagEnd::CodeBlock
                    | TagEnd::BlockQuote(_)
                    | TagEnd::List(_),
                ) => text.push_str("\n\n"),
                Event::End(TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead) => text.push('\n'),
                Event::End(TagEnd::TableCell) => text.push('\t'),
                _ => {}
            }
        }
        let mut lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
        lines.join("\n").trim().to_string()
    }
}

impl IssueRendererPort for MarkdownRenderer {
    fn render(&self, body: &IssueBody) -> Result<Rendition, RenditionTooLarge> {
        Rendition::new(Self::html(body.as_ref()), Self::text(body.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::MarkdownRenderer;
    use crate::domain::newsletter::ports::issue_renderer::IssueRendererPort;
    use crate::domain::newsletter::values::issue_body::IssueBody;
    use crate::domain::newsletter::values::rendition::{MAX_RENDITION_HTML_BYTES, Rendition};

    fn render(markdown: &str) -> Rendition {
        MarkdownRenderer::new()
            .render(&IssueBody::new(markdown).unwrap())
            .unwrap()
    }

    #[test]
    fn markdown_becomes_html_and_text() {
        let r = render("# Hello\n\nIt is *Friday*. See [the docs](https://example.com/docs).");
        assert_eq!(
            r.html(),
            "<h1>Hello</h1>\n<p>It is <em>Friday</em>. See <a href=\"https://example.com/docs\" \
             rel=\"noopener noreferrer\">the docs</a>.</p>\n"
        );
        assert_eq!(
            r.text(),
            "Hello\n\nIt is Friday. See the docs (https://example.com/docs)."
        );
    }

    #[test]
    fn raw_html_never_reaches_the_email() {
        let r = render(
            "<script>alert(1)</script>\n\nHi <img src=x onerror=alert(1)> <b>bold</b>\n\n\
             <div style=\"x\">block</div>",
        );
        for unsafe_part in ["<script", "alert", "onerror", "<b>", "<div", "style"] {
            assert!(
                !r.html().contains(unsafe_part),
                "{unsafe_part}: {}",
                r.html()
            );
            assert!(
                !r.text().contains(unsafe_part),
                "{unsafe_part}: {}",
                r.text()
            );
        }
        assert!(r.text().contains("Hi"));
    }

    #[test]
    fn only_https_and_mailto_targets_survive() {
        let r = render(
            "[a](javascript:alert(1)) [b](http://example.com) [c](mailto:ed@example.com) \
             ![d](http://example.com/pixel.gif) ![e](https://example.com/e.png) [f](/relative)",
        );
        assert!(!r.html().contains("javascript"), "{}", r.html());
        assert!(!r.html().contains("http://"), "{}", r.html());
        assert!(!r.html().contains("/relative"), "{}", r.html());
        assert!(r.html().contains("href=\"mailto:ed@example.com\""));
        assert!(r.html().contains("src=\"https://example.com/e.png\""));
        assert!(!r.text().contains("javascript") && !r.text().contains("http://"));
        assert!(r.text().contains("c (mailto:ed@example.com)"));
    }

    #[test]
    fn lists_and_code_keep_their_shape_in_text() {
        let r = render("Steps:\n\n- one\n- two\n\n```\nlet x = 1;\n```\n");
        assert_eq!(r.text(), "Steps:\n\n- one\n- two\n\nlet x = 1;");
        assert!(r.html().contains("<ul>") && r.html().contains("<pre><code>"));
    }

    #[test]
    fn a_body_whose_html_is_too_large_is_refused() {
        // Each `*a* ` is 4 bytes of Markdown and 11 of HTML (`<em>a</em> `).
        let body = "*a* ".repeat(MAX_RENDITION_HTML_BYTES / 10);
        let result = MarkdownRenderer::new().render(&IssueBody::new(&body).unwrap());
        assert!(result.is_err(), "rendered within the limit");
    }
}
