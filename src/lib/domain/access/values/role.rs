use thiserror::Error;

/// What an Account may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Manages Admins, and can do everything an Admin can.
    Owner,
    /// Runs the Newsletters.
    Admin,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not a role; expected owner or admin")]
pub struct RoleError(String);

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
        }
    }

    /// Owners and Admins both run the Newsletters.
    pub fn can_manage_newsletters(&self) -> bool {
        matches!(self, Role::Owner | Role::Admin)
    }

    pub fn can_manage_admins(&self) -> bool {
        matches!(self, Role::Owner)
    }
}

impl TryFrom<&str> for Role {
    type Error = RoleError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "owner" => Ok(Role::Owner),
            "admin" => Ok(Role::Admin),
            other => Err(RoleError(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Role;
    use claims::assert_err;

    #[test]
    fn only_owners_manage_admins() {
        assert!(Role::Owner.can_manage_admins());
        assert!(!Role::Admin.can_manage_admins());
    }

    #[test]
    fn admins_and_owners_manage_newsletters() {
        assert!(Role::Owner.can_manage_newsletters());
        assert!(Role::Admin.can_manage_newsletters());
    }

    #[test]
    fn roles_round_trip_through_strings() {
        for role in [Role::Owner, Role::Admin] {
            assert_eq!(Role::try_from(role.as_str()).unwrap(), role);
        }
    }

    #[test]
    fn unknown_roles_are_rejected() {
        assert_err!(Role::try_from("superuser"));
        assert_err!(Role::try_from("Owner"));
    }
}
