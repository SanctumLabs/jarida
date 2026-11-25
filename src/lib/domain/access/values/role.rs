use thiserror::Error;

/// What an Account may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Manages Admins, and can do everything an Admin can.
    Owner,
    /// Runs the Newsletters.
    Admin,
    /// Publishes their own Newsletters once an Admin has verified their Publisher Profile.
    Publisher,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not a role; expected owner, admin or publisher")]
pub struct RoleError(String);

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Publisher => "publisher",
        }
    }

    /// Owners and Admins are staff: they run the service and may act on any Newsletter.
    pub fn is_staff(&self) -> bool {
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
            "publisher" => Ok(Role::Publisher),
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
    fn owners_and_admins_are_staff_and_publishers_are_not() {
        assert!(Role::Owner.is_staff());
        assert!(Role::Admin.is_staff());
        assert!(!Role::Publisher.is_staff());
    }

    #[test]
    fn publishers_do_not_manage_admins() {
        assert!(!Role::Publisher.can_manage_admins());
    }

    #[test]
    fn roles_round_trip_through_strings() {
        for role in [Role::Owner, Role::Admin, Role::Publisher] {
            assert_eq!(Role::try_from(role.as_str()).unwrap(), role);
        }
    }

    #[test]
    fn unknown_roles_are_rejected() {
        assert_err!(Role::try_from("superuser"));
        assert_err!(Role::try_from("Owner"));
    }
}
