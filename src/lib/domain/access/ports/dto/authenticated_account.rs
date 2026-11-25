use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::SessionId;
use crate::domain::access::values::ReviewStatus;
use crate::domain::audit::Actor;

/// The Active Account behind a valid Access Token, and the live Session it was issued for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAccount {
    pub account: Account,
    pub session_id: SessionId,
    /// The Publisher's standing as it was when the request was authenticated. `None` for staff,
    /// and for a Publisher whose standing is not known, who may then only read.
    pub publisher: Option<PublisherStanding>,
}

/// What a Publisher may do, as their Publisher Profile says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublisherStanding {
    pub review_status: ReviewStatus,
}

impl AuthenticatedAccount {
    pub fn actor(&self) -> Actor {
        Actor::Account(self.account.id())
    }
}
