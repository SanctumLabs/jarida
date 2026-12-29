use crate::domain::access::entities::account::Account;
use crate::domain::access::ports::dto::admin::ListedAccount;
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

/// An Account in the Owner's list: with where its Invite's email stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedAccountResponseDto {
    #[serde(flatten)]
    account: AccountResponseDto,
    invite_email: Option<&'static str>,
}

impl From<&ListedAccount> for ListedAccountResponseDto {
    fn from(listed: &ListedAccount) -> Self {
        Self {
            account: AccountResponseDto::from(&listed.account),
            invite_email: listed.invite_email.map(|status| status.as_str()),
        }
    }
}
