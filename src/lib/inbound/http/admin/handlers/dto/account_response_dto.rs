use crate::domain::access::entities::account::Account;
use serde::Serialize;

/// An Account as the admin API shows it. Carries no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountResponseDto {
    id: String,
    email: String,
    role: &'static str,
    status: &'static str,
}

impl From<&Account> for AccountResponseDto {
    fn from(account: &Account) -> Self {
        Self {
            id: account.id().as_uuid().to_string(),
            email: account.email().to_string(),
            role: account.role().as_str(),
            status: account.status().as_str(),
        }
    }
}
