use thiserror::Error;

/// Where an Account is in its life. Only an Active Account can log in or act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountStatus {
    /// An Invite was sent and no password is set yet.
    Invited,
    /// May log in.
    Active,
    /// An Owner removed the Account; it may not log in.
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not an account status; expected invited, active or removed")]
pub struct AccountStatusError(String);

impl AccountStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AccountStatus::Invited => "invited",
            AccountStatus::Active => "active",
            AccountStatus::Removed => "removed",
        }
    }
}

impl TryFrom<&str> for AccountStatus {
    type Error = AccountStatusError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "invited" => Ok(AccountStatus::Invited),
            "active" => Ok(AccountStatus::Active),
            "removed" => Ok(AccountStatus::Removed),
            other => Err(AccountStatusError(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AccountStatus;
    use claims::assert_err;

    #[test]
    fn statuses_round_trip_through_strings() {
        for status in [
            AccountStatus::Invited,
            AccountStatus::Active,
            AccountStatus::Removed,
        ] {
            assert_eq!(AccountStatus::try_from(status.as_str()).unwrap(), status);
        }
    }

    #[test]
    fn unknown_statuses_are_rejected() {
        assert_err!(AccountStatus::try_from("suspended"));
        assert_err!(AccountStatus::try_from("Active"));
    }
}
