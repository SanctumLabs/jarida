use crate::domain::access::values::InviteToken;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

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
    use super::{confirmation_link, invite_link};
    use crate::domain::access::values::InviteToken;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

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
