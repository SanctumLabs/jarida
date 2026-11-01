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

#[cfg(test)]
mod tests {
    use super::confirmation_link;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

    #[test]
    fn the_confirmation_link_points_at_the_confirm_route() {
        let token = ConfirmationToken::generate();

        assert_eq!(
            confirmation_link("http://127.0.0.1:8900/", &token),
            format!("http://127.0.0.1:8900/api/v1/subscriptions/confirm?token={token}")
        );
    }
}
