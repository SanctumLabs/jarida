//! The list-management headers every Issue Email carries: `List-Unsubscribe` (RFC 2369),
//! `List-Unsubscribe-Post` (RFC 8058) and `List-Id` (RFC 2919). Gmail, Yahoo and Outlook refuse
//! bulk mail without the first two.

use thiserror::Error;

/// The value RFC 8058 requires in `List-Unsubscribe-Post`.
pub const ONE_CLICK_POST: &str = "List-Unsubscribe=One-Click";

/// The three headers, with values that are safe to place in a message header. Deliberately not
/// `Debug`: the unsubscribe URL carries an Unsubscribe Token.
#[derive(Clone, PartialEq, Eq)]
pub struct ListHeaders {
    unsubscribe_url: String,
    list_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ListHeadersError {
    #[error(
        "the unsubscribe URL must be an absolute http(s) URL with no spaces, angle brackets or line breaks"
    )]
    UnsubscribeUrl,
    #[error("the List-Id must be a dotted identifier such as <newsletter-id>.lists.example.com")]
    ListId,
}

impl ListHeaders {
    /// `unsubscribe_url` is the one-click URL carrying the Subscription's Unsubscribe Token. It
    /// must be `https`: RFC 8058 §3.1 requires it, and over plain HTTP the token would travel
    /// in the clear.
    /// `list_id` is the bare identifier (`<uuid>.lists.example.com`), without angle brackets.
    ///
    /// Both are refused if they could break out of their header: a line break would inject
    /// another header, and an angle bracket would end the `<...>` early.
    pub fn new(unsubscribe_url: &str, list_id: &str) -> Result<Self, ListHeadersError> {
        let header_safe = |value: &str| {
            !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_ascii_graphic() && c != '<' && c != '>')
        };
        if !header_safe(unsubscribe_url) || !unsubscribe_url.starts_with("https://") {
            return Err(ListHeadersError::UnsubscribeUrl);
        }
        // RFC 2919: dot-atom text, with at least one dot.
        let atom_char = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(c);
        let dot_atom = list_id.contains('.')
            && list_id
                .split('.')
                .all(|atom| !atom.is_empty() && atom.chars().all(atom_char));
        if !dot_atom || list_id.len() > 255 {
            return Err(ListHeadersError::ListId);
        }
        Ok(Self {
            unsubscribe_url: unsubscribe_url.to_string(),
            list_id: list_id.to_string(),
        })
    }

    /// The headers as name and value pairs, in a stable order.
    pub fn pairs(&self) -> [(&'static str, String); 3] {
        [
            ("List-Id", format!("<{}>", self.list_id)),
            ("List-Unsubscribe", format!("<{}>", self.unsubscribe_url)),
            ("List-Unsubscribe-Post", ONE_CLICK_POST.to_string()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str =
        "https://api.example.com/api/v1/subscriptions/unsubscribe/one-click?token=a.b";
    const LIST_ID: &str = "0b9e3c1e-5d6a-4b8e-9a7f-2f1d3c4b5a69.lists.example.com";

    #[test]
    fn builds_the_three_headers() {
        let headers = ListHeaders::new(URL, LIST_ID).unwrap();

        assert_eq!(
            headers.pairs(),
            [
                ("List-Id", format!("<{LIST_ID}>")),
                ("List-Unsubscribe", format!("<{URL}>")),
                (
                    "List-Unsubscribe-Post",
                    "List-Unsubscribe=One-Click".to_string()
                ),
            ]
        );
    }

    #[test]
    fn refuses_an_unsubscribe_url_that_could_break_out_of_its_header() {
        for url in [
            "",
            "api.example.com/unsubscribe",
            "http://api.example.com/api/v1/subscriptions/unsubscribe/one-click?token=a.b",
            "mailto:unsubscribe@example.com",
            "https://example.com/u?t=a\r\nBcc: victim@example.com",
            "https://example.com/u?t=a>, <https://evil.example.com",
            "https://example.com/u t",
        ] {
            assert_eq!(
                ListHeaders::new(url, LIST_ID).err(),
                Some(ListHeadersError::UnsubscribeUrl),
                "{url:?}"
            );
        }
    }

    #[test]
    fn refuses_a_list_id_that_is_not_a_dotted_identifier() {
        for id in [
            "",
            "nodot",
            ".leading",
            "trailing.",
            "two..dots",
            "has space.example.com",
            "<bracketed.example.com>",
            "line\nbreak.example.com",
        ] {
            assert_eq!(
                ListHeaders::new(URL, id).err(),
                Some(ListHeadersError::ListId),
                "{id:?}"
            );
        }
    }
}
