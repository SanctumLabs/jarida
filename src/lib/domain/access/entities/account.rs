use crate::domain::access::values::{AccountStatus, Role};
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;
use thiserror::Error;

/// Someone who can log in to the API, identified by their Email Address.
///
/// An Account is only ever Active after it was Invited (or created as an Owner), and only Active
/// Accounts can log in or act.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    id: AccountId,
    email: EmailAddress,
    role: Role,
    status: AccountStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("only an invited account can be activated")]
pub struct AccountNotInvited;

/// Why an Account cannot be invited again.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReinviteRefused {
    #[error("an active account cannot be invited again")]
    AlreadyActive,

    /// An Invite makes someone an Admin, and must never turn a Publisher into one, whatever
    /// their Account Status.
    #[error("a publisher account cannot be invited as an admin")]
    Publisher,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("only an unverified account can verify its email address")]
pub struct NotUnverified;

impl Account {
    /// A new Owner, who needs no Invite and is Active at once.
    pub fn owner(email: EmailAddress) -> Self {
        Self::restore(AccountId::new(), email, Role::Owner, AccountStatus::Active)
    }

    /// A new Admin, Invited and not yet able to log in.
    pub fn invited_admin(email: EmailAddress) -> Self {
        Self::restore(AccountId::new(), email, Role::Admin, AccountStatus::Invited)
    }

    /// A new Publisher, who signed up and has not yet verified their Email Address.
    pub fn unverified_publisher(email: EmailAddress) -> Self {
        Self::restore(
            AccountId::new(),
            email,
            Role::Publisher,
            AccountStatus::Unverified,
        )
    }

    /// An existing Account, rebuilt from storage.
    pub fn restore(id: AccountId, email: EmailAddress, role: Role, status: AccountStatus) -> Self {
        Self {
            id,
            email,
            role,
            status,
        }
    }

    pub fn id(&self) -> AccountId {
        self.id
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn status(&self) -> AccountStatus {
        self.status
    }

    pub fn is_active(&self) -> bool {
        self.status == AccountStatus::Active
    }

    /// An Invited Account accepted its Invite and may now log in.
    pub fn activate(&mut self) -> Result<(), AccountNotInvited> {
        if self.status != AccountStatus::Invited {
            return Err(AccountNotInvited);
        }
        self.status = AccountStatus::Active;
        Ok(())
    }

    /// An Unverified Publisher proved they own their email address and may now log in.
    pub fn verify_email(&mut self) -> Result<(), NotUnverified> {
        if self.status != AccountStatus::Unverified {
            return Err(NotUnverified);
        }
        self.status = AccountStatus::Active;
        Ok(())
    }

    /// Invite the Account again: an Invited one stays Invited (with a new Invite), a Removed one
    /// becomes Invited. Invitations are for Admins, so the Account comes back as an Admin, even
    /// if it was an Owner. An Active one has nothing to be invited to, and a Publisher, in any
    /// Account Status, is never made an Admin. Only Publishers are ever Unverified.
    pub fn reinvite(&mut self) -> Result<(), ReinviteRefused> {
        if self.role == Role::Publisher || self.status == AccountStatus::Unverified {
            return Err(ReinviteRefused::Publisher);
        }
        if self.status == AccountStatus::Active {
            return Err(ReinviteRefused::AlreadyActive);
        }
        self.status = AccountStatus::Invited;
        self.role = Role::Admin;
        Ok(())
    }

    /// Turn an abandoned Publisher sign-up into an Invited Admin: an Invite may take over an
    /// Unverified Publisher Account once none of its verification links is live, since no one
    /// ever proved they hold the address. Whether a link is live is judged by the datastore,
    /// atomically with the takeover. Any other Account is refused as [Self::reinvite] refuses it.
    pub fn take_over_abandoned_sign_up(&mut self) -> Result<(), ReinviteRefused> {
        if self.role != Role::Publisher || self.status != AccountStatus::Unverified {
            return self.reinvite();
        }
        self.status = AccountStatus::Invited;
        self.role = Role::Admin;
        Ok(())
    }

    pub fn remove(&mut self) {
        self.status = AccountStatus::Removed;
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, ReinviteRefused};
    use crate::domain::access::values::{AccountStatus, Role};
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;

    fn email() -> EmailAddress {
        EmailAddress::new("ada@example.com").unwrap()
    }

    fn invited() -> Account {
        Account::invited_admin(email())
    }

    #[test]
    fn an_abandoned_sign_up_is_taken_over_as_an_invited_admin() {
        let mut account = Account::unverified_publisher(email());
        account.take_over_abandoned_sign_up().unwrap();
        assert_eq!(account.role(), Role::Admin);
        assert_eq!(account.status(), AccountStatus::Invited);
    }

    #[test]
    fn only_an_unverified_publisher_is_taken_over() {
        for status in [AccountStatus::Active, AccountStatus::Removed] {
            let mut account = Account::restore(AccountId::new(), email(), Role::Publisher, status);
            assert_eq!(
                account.take_over_abandoned_sign_up(),
                Err(ReinviteRefused::Publisher)
            );
            assert_eq!(account.role(), Role::Publisher);
        }
    }

    #[test]
    fn an_invited_admin_activates() {
        let mut account = invited();
        account.activate().unwrap();
        assert_eq!(account.status(), AccountStatus::Active);
        assert_eq!(account.role(), Role::Admin);
    }

    #[test]
    fn an_active_account_cannot_be_activated_again() {
        let mut account = Account::owner(email());
        assert!(account.activate().is_err());
        assert_eq!(account.status(), AccountStatus::Active);
    }

    #[test]
    fn a_removed_admin_can_be_reinvited() {
        let mut account = invited();
        account.activate().unwrap();
        account.remove();
        account.reinvite().unwrap();
        assert_eq!(account.status(), AccountStatus::Invited);
    }

    #[test]
    fn reinviting_a_removed_owner_makes_them_an_invited_admin() {
        let mut account = Account::owner(email());
        account.remove();
        account.reinvite().unwrap();
        assert_eq!(account.status(), AccountStatus::Invited);
        assert_eq!(account.role(), Role::Admin);
    }

    #[test]
    fn an_invited_admin_stays_invited_when_reinvited() {
        let mut account = invited();
        account.reinvite().unwrap();
        assert_eq!(account.status(), AccountStatus::Invited);
    }

    #[test]
    fn a_publisher_in_any_status_cannot_be_reinvited() {
        // An Invite makes someone an Admin, and must never turn a Publisher into one.
        for status in [
            AccountStatus::Removed,
            AccountStatus::Unverified,
            AccountStatus::Active,
        ] {
            let mut account = Account::restore(AccountId::new(), email(), Role::Publisher, status);
            assert_eq!(
                account.reinvite(),
                Err(ReinviteRefused::Publisher),
                "{status:?}"
            );
            assert_eq!(account.role(), Role::Publisher, "{status:?}");
            assert_eq!(account.status(), status, "{status:?}");
        }
    }

    #[test]
    fn an_active_admin_cannot_be_reinvited() {
        let mut account = invited();
        account.activate().unwrap();
        assert_eq!(account.reinvite(), Err(ReinviteRefused::AlreadyActive));
        assert_eq!(account.status(), AccountStatus::Active);
    }

    #[test]
    fn removing_makes_any_account_removed() {
        for mut account in [invited(), Account::owner(email())] {
            account.remove();
            assert_eq!(account.status(), AccountStatus::Removed);
        }
    }

    #[test]
    fn only_active_accounts_are_active() {
        let mut account = invited();
        assert!(!account.is_active());
        account.activate().unwrap();
        assert!(account.is_active());
        account.remove();
        assert!(!account.is_active());
    }

    #[test]
    fn owners_start_active_and_invited_admins_start_invited() {
        assert!(Account::owner(email()).is_active());
        assert_eq!(Account::owner(email()).role(), Role::Owner);
        assert_eq!(invited().status(), AccountStatus::Invited);
    }

    #[test]
    fn a_new_publisher_is_unverified() {
        let account = Account::unverified_publisher(email());
        assert_eq!(account.role(), Role::Publisher);
        assert_eq!(account.status(), AccountStatus::Unverified);
    }

    #[test]
    fn an_unverified_account_is_not_active() {
        let account = Account::restore(
            AccountId::new(),
            email(),
            Role::Publisher,
            AccountStatus::Unverified,
        );
        assert!(!account.is_active());
    }

    #[test]
    fn verifying_the_email_activates_an_unverified_account() {
        let mut account = Account::restore(
            AccountId::new(),
            email(),
            Role::Publisher,
            AccountStatus::Unverified,
        );
        account.verify_email().unwrap();
        assert_eq!(account.status(), AccountStatus::Active);
        assert!(account.is_active());
    }

    #[test]
    fn only_an_unverified_account_verifies_its_email() {
        for mut account in [invited(), Account::owner(email())] {
            let before = account.status();
            assert!(account.verify_email().is_err());
            assert_eq!(account.status(), before);
        }
    }
}
