//! The message of an Issue Email: the Issue as rendered at Send, a footer with the Postal Address
//! and an Unsubscribe link, and the list headers bulk mail must carry.

use anyhow::anyhow;

use crate::domain::newsletter::ports::issue_mailer::IssueEmail;
use crate::outbound::email::escape_html;
use crate::outbound::email::list_headers::ListHeaders;

/// Where an Issue Email's links point, and the domain its `List-Id` sits under.
#[derive(Debug, Clone)]
pub struct IssueLinks {
    /// The Unsubscribe page (`subscriptions.unsubscribe_url`); the footer links to it.
    unsubscribe_page_url: String,
    /// The one-click route on this application, for `List-Unsubscribe`.
    one_click_url: String,
    /// The domain of the sending address: each Newsletter's `List-Id` is `<id>.<domain>`.
    list_domain: String,
}

impl IssueLinks {
    /// # Errors
    ///
    /// If `sender` (`email.sender`, `Name <local@domain>` or `local@domain`) has no domain.
    pub fn new(
        app_base_url: &str,
        unsubscribe_page_url: String,
        sender: &str,
    ) -> anyhow::Result<Self> {
        let address = sender
            .rsplit_once('<')
            .map_or(sender, |(_, rest)| rest.trim_end_matches('>'))
            .trim();
        let list_domain = address
            .rsplit_once('@')
            .map(|(_, domain)| domain.to_ascii_lowercase())
            .filter(|domain| domain.contains('.'))
            .ok_or_else(|| anyhow!("email.sender has no domain to put List-Id under"))?;
        Ok(Self {
            unsubscribe_page_url,
            one_click_url: format!(
                "{}/api/v1/subscriptions/unsubscribe/one-click",
                app_base_url.trim_end_matches('/')
            ),
            list_domain,
        })
    }

    /// `url` carrying `token`, after any query `url` already has.
    fn with_token(url: &str, token: &str) -> String {
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}token={token}")
    }
}

/// The parts of one Issue Email.
pub struct IssueMessage {
    pub subject: String,
    pub html: String,
    pub text: String,
    /// `None` when the one-click URL is not `https` (local development): the headers are then
    /// left out rather than sent with a token in the clear.
    pub list_headers: Option<ListHeaders>,
}

/// Builds the message of `email`. The links carry the Subscription's Unsubscribe Token, so the
/// result is placed in the message and nowhere else.
pub fn issue_message(links: &IssueLinks, email: &IssueEmail<'_>) -> IssueMessage {
    let token = email.unsubscribe_token.as_str();
    let page_link = IssueLinks::with_token(&links.unsubscribe_page_url, token);
    let one_click = IssueLinks::with_token(&links.one_click_url, token);
    let list_id = format!("{}.{}", email.newsletter_id.as_uuid(), links.list_domain);
    let address = email.postal_address.as_ref();
    let name = email.newsletter_name.as_ref();
    let html = format!(
        "{body}<hr>\
         <p style=\"font-size:12px;color:#666\">You are receiving {name} because you subscribed \
         to it. <a href=\"{link}\">Unsubscribe</a></p>\
         <p style=\"font-size:12px;color:#666\">{address}</p>",
        body = email.rendition.html(),
        name = escape_html(name),
        link = escape_html(&page_link),
        address = escape_html(address).replace('\n', "<br>"),
    );
    let text = format!(
        "{body}\n\n--\nYou are receiving {name} because you subscribed to it.\n\
         Unsubscribe: {page_link}\n{address}",
        body = email.rendition.text(),
    );
    IssueMessage {
        subject: email.subject.as_ref().to_string(),
        html,
        text,
        list_headers: ListHeaders::new(&one_click, &list_id).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::{IssueLinks, issue_message};
    use crate::domain::access::values::PostalAddress;
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::ports::issue_mailer::IssueEmail;
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::rendition::Rendition;
    use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;

    struct Parts {
        newsletter_id: NewsletterId,
        name: NewsletterName,
        subject: IssueSubject,
        rendition: Rendition,
        address: PostalAddress,
        token: UnsubscribeToken,
    }

    fn parts() -> Parts {
        Parts {
            newsletter_id: NewsletterId::new(),
            name: NewsletterName::new("Rust & Friends").unwrap(),
            subject: IssueSubject::new("This week").unwrap(),
            rendition: Rendition::new("<p>Hello</p>".into(), "Hello".into()).unwrap(),
            address: PostalAddress::new("1 Main St\nNairobi").unwrap(),
            token: UnsubscribeToken::from_parts(SubscriptionId::new(), "mac").unwrap(),
        }
    }

    fn email(p: &Parts) -> IssueEmail<'_> {
        IssueEmail {
            newsletter_id: &p.newsletter_id,
            newsletter_name: &p.name,
            subject: &p.subject,
            rendition: &p.rendition,
            postal_address: &p.address,
            unsubscribe_token: &p.token,
        }
    }

    fn links(base: &str) -> IssueLinks {
        IssueLinks::new(
            base,
            "https://jarida.example.com/unsubscribe".to_string(),
            "Jarida <newsletter@Mail.Example.com>",
        )
        .unwrap()
    }

    #[test]
    fn the_footer_carries_the_address_and_the_unsubscribe_page() {
        let p = parts();
        let message = issue_message(&links("https://api.example.com/"), &email(&p));
        let page = format!(
            "https://jarida.example.com/unsubscribe?token={}",
            p.token.as_str()
        );

        assert_eq!(message.subject, "This week");
        assert!(message.html.starts_with("<p>Hello</p><hr>"));
        assert!(message.html.contains(&format!("<a href=\"{page}\">")));
        assert!(message.html.contains("1 Main St<br>Nairobi"));
        assert!(message.html.contains("Rust &amp; Friends"));
        assert!(message.text.contains(&format!("Unsubscribe: {page}")));
        assert!(message.text.ends_with("1 Main St\nNairobi"));
    }

    #[test]
    fn the_list_headers_name_the_newsletter_and_the_one_click_route() {
        let p = parts();
        let message = issue_message(&links("https://api.example.com/"), &email(&p));
        let pairs = message.list_headers.unwrap().pairs();

        assert_eq!(
            pairs[0].1,
            format!("<{}.mail.example.com>", p.newsletter_id.as_uuid())
        );
        assert_eq!(
            pairs[1].1,
            format!(
                "<https://api.example.com/api/v1/subscriptions/unsubscribe/one-click?token={}>",
                p.token.as_str()
            )
        );
    }

    #[test]
    fn over_plain_http_the_list_headers_are_left_out() {
        let p = parts();
        let message = issue_message(&links("http://127.0.0.1:8000"), &email(&p));

        assert!(message.list_headers.is_none());
    }

    #[test]
    fn a_sender_without_a_domain_is_refused() {
        for sender in ["Jarida", "Jarida <newsletter>", "x@localhost"] {
            assert!(IssueLinks::new("https://a.example.com", String::new(), sender).is_err());
        }
        assert!(IssueLinks::new("https://a.example.com", String::new(), "n@example.com").is_ok());
    }

    #[test]
    fn the_largest_footer_fits_in_its_reserve() {
        use crate::domain::newsletter::values::rendition::FOOTER_RESERVE_BYTES;
        // Every character of the name and the address escapes to an entity.
        let p = Parts {
            name: NewsletterName::new(&"&".repeat(100)).unwrap(),
            address: PostalAddress::new(&"\"".repeat(300)).unwrap(),
            ..parts()
        };
        let links = IssueLinks::new(
            "https://api.example.com",
            format!("https://jarida.example.com/{}?lang=en", "u".repeat(400)),
            "Jarida <newsletter@example.com>",
        )
        .unwrap();

        let message = issue_message(&links, &email(&p));

        let footer = message.html.len() - p.rendition.html().len();
        assert!(footer <= FOOTER_RESERVE_BYTES, "{footer} bytes");
    }
}
