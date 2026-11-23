use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;

/// Issues and checks Unsubscribe Tokens, so the domain stays free of crypto crates.
///
/// A token is derived from the Subscription id and a secret key, never stored. Rotating the key
/// invalidates every token already sent.
pub trait UnsubscribeTokensPort: Send + Sync + Clone + 'static {
    /// The token for a Subscription. The same Subscription always gets the same token.
    fn issue(&self, subscription_id: &SubscriptionId) -> UnsubscribeToken;

    /// Whether the token was issued by this key for the Subscription it names. The comparison
    /// takes the same time wherever it differs.
    fn verify(&self, token: &UnsubscribeToken) -> bool;
}
