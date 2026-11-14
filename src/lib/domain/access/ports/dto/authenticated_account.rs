use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::SessionId;
use crate::domain::audit::Actor;

/// The Active Account behind a valid Access Token, and the live Session it was issued for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAccount {
    pub account: Account,
    pub session_id: SessionId,
}

impl AuthenticatedAccount {
    pub fn actor(&self) -> Actor {
        Actor::Account(self.account.id())
    }
}
