/*!
Who may do what to a Newsletter.

Owners and Admins (staff) may manage every Newsletter and do anything to it. A Publisher may
manage only the Newsletters they own, and what they may do to those follows their Review Status
([ReviewStatus::may_publish], [ReviewStatus::may_unpublish], [ReviewStatus::may_write],
[ReviewStatus::may_upload_images]). A
Publisher whose standing is not known may only read.

A Newsletter the caller may not manage is to be answered as if it did not exist.
*/

use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::values::ReviewStatus;
use crate::domain::newsletter::entities::newsletter::Newsletter;

/// Whether `caller` may manage `newsletter` at all: see it, and act on it as far as the other
/// rules here allow.
pub fn may_manage(caller: &AuthenticatedAccount, newsletter: &Newsletter) -> bool {
    let account = &caller.account;
    if account.role().is_staff() {
        return true;
    }
    account.is_active() && newsletter.owner_id() == &account.id()
}

/// Whether `caller` may Publish or republish a Newsletter they may manage.
pub fn may_publish(caller: &AuthenticatedAccount) -> bool {
    allows(caller, ReviewStatus::may_publish)
}

/// Whether `caller` may Unpublish a Newsletter they may manage.
pub fn may_unpublish(caller: &AuthenticatedAccount) -> bool {
    allows(caller, ReviewStatus::may_unpublish)
}

/// Whether `caller` may change anything at all: create, edit, delete, restore or change images.
pub fn may_write(caller: &AuthenticatedAccount) -> bool {
    allows(caller, ReviewStatus::may_write)
}

/// Whether `caller` may upload an Icon or Banner (start and confirm an upload) to a Newsletter
/// they may manage. Removing one needs only [may_write].
pub fn may_upload_images(caller: &AuthenticatedAccount) -> bool {
    allows(caller, ReviewStatus::may_upload_images)
}

/// Staff may do anything; a Publisher what their Review Status allows, and nothing when it is
/// not known.
fn allows(caller: &AuthenticatedAccount, right: fn(&ReviewStatus) -> bool) -> bool {
    if caller.account.role().is_staff() {
        return true;
    }
    caller
        .publisher
        .is_some_and(|standing| right(&standing.review_status))
}

#[cfg(test)]
mod tests {
    use super::{may_manage, may_publish, may_unpublish, may_upload_images, may_write};
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::SessionId;
    use crate::domain::access::ports::dto::authenticated_account::{
        AuthenticatedAccount, PublisherStanding,
    };
    use crate::domain::access::values::{AccountStatus, ReviewStatus, Role};
    use crate::domain::newsletter::entities::newsletter::Newsletter;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::slug::Slug;
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;

    fn caller(
        role: Role,
        status: AccountStatus,
        review_status: Option<ReviewStatus>,
    ) -> AuthenticatedAccount {
        AuthenticatedAccount {
            account: Account::restore(
                AccountId::new(),
                EmailAddress::new("someone@example.com").unwrap(),
                role,
                status,
            ),
            session_id: SessionId::new(),
            publisher: review_status.map(|review_status| PublisherStanding { review_status }),
        }
    }

    fn owned_by(owner: AccountId) -> Newsletter {
        let name = NewsletterName::new("Weekly Rust").unwrap();
        Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Rust news").unwrap(),
            owner,
        )
    }

    #[test]
    fn staff_manage_every_newsletter_and_may_do_anything() {
        for role in [Role::Owner, Role::Admin] {
            let staff = caller(role, AccountStatus::Active, None);
            assert!(may_manage(&staff, &owned_by(AccountId::new())));
            assert!(may_publish(&staff));
            assert!(may_unpublish(&staff));
            assert!(may_write(&staff));
            assert!(may_upload_images(&staff));
        }
    }

    #[test]
    fn a_publisher_manages_only_their_own_newsletters() {
        let publisher = caller(
            Role::Publisher,
            AccountStatus::Active,
            Some(ReviewStatus::Verified),
        );

        assert!(may_manage(&publisher, &owned_by(publisher.account.id())));
        assert!(!may_manage(&publisher, &owned_by(AccountId::new())));
    }

    #[test]
    fn a_publisher_whose_account_is_not_active_manages_nothing() {
        for status in [AccountStatus::Unverified, AccountStatus::Removed] {
            let publisher = caller(Role::Publisher, status, Some(ReviewStatus::Verified));
            assert!(!may_manage(&publisher, &owned_by(publisher.account.id())));
        }
    }

    #[test]
    fn a_publishers_rights_follow_their_review_status() {
        // (status, manage their own, publish or republish, unpublish, write, upload images).
        // Taking content down is always safe, so every Publisher but a Suspended one may
        // unpublish. Only a reviewed Publisher may upload images.
        let table = [
            (ReviewStatus::NotSubmitted, true, false, true, true, false),
            (ReviewStatus::AwaitingReview, true, false, true, true, false),
            (ReviewStatus::Verified, true, true, true, true, true),
            (ReviewStatus::Rejected, true, false, true, true, false),
            (
                ReviewStatus::AwaitingReReview,
                true,
                false,
                true,
                true,
                true,
            ),
            (ReviewStatus::Suspended, true, false, false, false, false),
        ];
        for (status, manage, publish, unpublish, write, images) in table {
            let publisher = caller(Role::Publisher, AccountStatus::Active, Some(status));
            let own = owned_by(publisher.account.id());
            assert_eq!(may_manage(&publisher, &own), manage, "manage {status:?}");
            assert_eq!(may_publish(&publisher), publish, "publish {status:?}");
            assert_eq!(may_unpublish(&publisher), unpublish, "unpublish {status:?}");
            assert_eq!(may_write(&publisher), write, "write {status:?}");
            assert_eq!(may_upload_images(&publisher), images, "images {status:?}");
        }
    }

    #[test]
    fn a_publisher_with_no_known_standing_may_only_read() {
        let publisher = caller(Role::Publisher, AccountStatus::Active, None);

        assert!(may_manage(&publisher, &owned_by(publisher.account.id())));
        assert!(!may_publish(&publisher));
        assert!(!may_unpublish(&publisher));
        assert!(!may_write(&publisher));
        assert!(!may_upload_images(&publisher));
    }
}
