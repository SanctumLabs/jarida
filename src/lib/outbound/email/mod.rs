use crate::domain::access::values::InviteToken;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;

pub mod email_sender;
pub mod log_email_sender;
pub mod resend_email_sender;

/// The link in a Confirmation Request: the confirm route, carrying `token`, on the application
/// reachable at `base_url`.
fn confirmation_link(base_url: &str, token: &ConfirmationToken) -> String {
    format!(
        "{}/api/v1/subscriptions/confirm?token={token}",
        base_url.trim_end_matches('/')
    )
}

/// The subject of a Confirmation Request: it names the Newsletter being subscribed to.
fn confirmation_subject(newsletter: &NewsletterName) -> String {
    format!("Confirm your subscription to {newsletter}")
}

/// `text` with the characters HTML gives meaning to replaced by entities, so it can be placed in
/// an HTML message as text.
fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The link in an Invite email: `invite_url`, the page that accepts an Invite, carrying `token`.
/// The token is a credential, so the link is built only to be placed in the message itself.
fn invite_link(invite_url: &str, token: &InviteToken) -> String {
    let separator = if invite_url.contains('?') { '&' } else { '?' };
    format!("{invite_url}{separator}token={}", token.as_ref())
}

/// The subject of every Invite email.
const INVITE_SUBJECT: &str = "You have been invited to administer Jarida";

#[cfg(test)]
mod tests {
    use super::{confirmation_link, confirmation_subject, escape_html, invite_link};
    use crate::domain::access::values::InviteToken;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;

    #[test]
    fn the_confirmation_subject_names_the_newsletter() {
        assert_eq!(
            confirmation_subject(&NewsletterName::new("Weekly Rust").unwrap()),
            "Confirm your subscription to Weekly Rust"
        );
    }

    #[test]
    fn html_special_characters_are_escaped() {
        assert_eq!(
            escape_html(r#"Rust & <Friends> "it's""#),
            "Rust &amp; &lt;Friends&gt; &quot;it&#39;s&quot;"
        );
    }

    #[test]
    fn the_confirmation_link_points_at_the_confirm_route() {
        let token = ConfirmationToken::generate();

        assert_eq!(
            confirmation_link("http://127.0.0.1:8900/", &token),
            format!("http://127.0.0.1:8900/api/v1/subscriptions/confirm?token={token}")
        );
    }

    #[test]
    fn the_invite_link_appends_the_token() {
        let token = InviteToken::generate();
        let t = token.as_ref();

        assert_eq!(
            invite_link("https://admin.example.com/invite", &token),
            format!("https://admin.example.com/invite?token={t}")
        );
        assert_eq!(
            invite_link("https://admin.example.com/invite?x=1", &token),
            format!("https://admin.example.com/invite?x=1&token={t}")
        );
    }
}
