use crate::domain::access::entities::account::Account;
use crate::domain::access::values::{AccountStatus, Role};
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::shared::ids::AccountId;
use anyhow::Context;
use uuid::Uuid;

/// An `accounts` row.
pub struct AccountRow {
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub status: String,
}

impl TryFrom<AccountRow> for Account {
    type Error = anyhow::Error;

    fn try_from(row: AccountRow) -> Result<Self, Self::Error> {
        let context = || format!("account {} is stored with invalid data", row.id);
        Ok(Account::restore(
            AccountId::from(row.id),
            EmailAddress::new(&row.email).with_context(context)?,
            Role::try_from(row.role.as_str()).with_context(context)?,
            AccountStatus::try_from(row.status.as_str()).with_context(context)?,
        ))
    }
}
