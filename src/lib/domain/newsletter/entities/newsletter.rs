use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::values::description::Description;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use crate::domain::newsletter::values::slug::Slug;
use crate::domain::shared::ids::AccountId;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// When an Admin did something to a Newsletter, and which one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub at: DateTime<Utc>,
    pub by: AccountId,
}

/// A publication people subscribe to receive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newsletter {
    id: NewsletterId,
    name: NewsletterName,
    slug: Slug,
    description: Description,
    created_by: AccountId,
    /// The Account that owns the Newsletter and may manage it. It starts as `created_by` and
    /// never changes.
    owner_id: AccountId,
    status: NewsletterStatus,
    /// The status it had when it was Deleted, which Restore returns it to. Set exactly while
    /// Deleted.
    status_before_delete: Option<NewsletterStatus>,
    /// When it was last Published, and by whom. Kept after that, while Unpublished or Deleted.
    published: Option<Stamp>,
    /// Set while Deleted, cleared on Restore.
    deleted: Option<Stamp>,
    icon: Option<ObjectKey>,
    banner: Option<ObjectKey>,
}

/// What [`Newsletter::publish`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publication {
    /// It became Published: from Draft, or, when `republish`, from Unpublished.
    Published {
        republish: bool,
    },
    AlreadyPublished,
}

/// What [`Newsletter::unpublish`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unpublish {
    Done,
    AlreadyUnpublished,
}

/// Why [`Newsletter::unpublish`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum UnpublishRefused {
    #[error("the newsletter is a draft, so it is not published")]
    NotPublished,

    #[error("the newsletter is deleted")]
    Deleted,
}

/// The Newsletter is Deleted, so it cannot be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the newsletter is deleted")]
pub struct NewsletterDeleted;

/// The Newsletter is already Deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the newsletter is already deleted")]
pub struct AlreadyDeleted;

/// Why [`Newsletter::restore`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RestoreRefused {
    #[error("the newsletter is not deleted")]
    NotDeleted,

    #[error(
        "the newsletter was deleted for longer than its restore window and is permanently deleted"
    )]
    PermanentlyDeleted,
}

impl Newsletter {
    /// What creating a Newsletter produces: a Draft with a new identity, owned by its creator.
    pub fn draft(
        name: NewsletterName,
        slug: Slug,
        description: Description,
        created_by: AccountId,
    ) -> Self {
        Self::restore_from_storage(
            NewsletterId::new(),
            name,
            slug,
            description,
            created_by,
            created_by,
            NewsletterStatus::Draft,
            None,
            None,
            None,
            None,
            None,
        )
    }

    /// A Newsletter that already exists, rebuilt from storage.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_from_storage(
        id: NewsletterId,
        name: NewsletterName,
        slug: Slug,
        description: Description,
        created_by: AccountId,
        owner_id: AccountId,
        status: NewsletterStatus,
        status_before_delete: Option<NewsletterStatus>,
        published: Option<Stamp>,
        deleted: Option<Stamp>,
        icon: Option<ObjectKey>,
        banner: Option<ObjectKey>,
    ) -> Self {
        Self {
            id,
            name,
            slug,
            description,
            created_by,
            owner_id,
            status,
            status_before_delete,
            published,
            deleted,
            icon,
            banner,
        }
    }

    /// Make a Draft or Unpublished Newsletter Published, stamping who did it and when.
    /// Publishing a Published Newsletter changes nothing.
    ///
    /// # Errors
    ///
    /// - [NewsletterDeleted] if the Newsletter is Deleted.
    pub fn publish(
        &mut self,
        by: AccountId,
        now: DateTime<Utc>,
    ) -> Result<Publication, NewsletterDeleted> {
        let republish = match self.status {
            NewsletterStatus::Deleted => return Err(NewsletterDeleted),
            NewsletterStatus::Published => return Ok(Publication::AlreadyPublished),
            NewsletterStatus::Draft => false,
            NewsletterStatus::Unpublished => true,
        };
        self.status = NewsletterStatus::Published;
        self.published = Some(Stamp { at: now, by });
        Ok(Publication::Published { republish })
    }

    /// Take a Published Newsletter down. Its last publication stays recorded. Unpublishing an
    /// Unpublished Newsletter changes nothing.
    ///
    /// # Errors
    ///
    /// - [UnpublishRefused::NotPublished] if it is a Draft.
    /// - [UnpublishRefused::Deleted] if it is Deleted.
    pub fn unpublish(&mut self) -> Result<Unpublish, UnpublishRefused> {
        match self.status {
            NewsletterStatus::Draft => Err(UnpublishRefused::NotPublished),
            NewsletterStatus::Deleted => Err(UnpublishRefused::Deleted),
            NewsletterStatus::Unpublished => Ok(Unpublish::AlreadyUnpublished),
            NewsletterStatus::Published => {
                self.status = NewsletterStatus::Unpublished;
                Ok(Unpublish::Done)
            }
        }
    }

    /// Change the Newsletter Name. The Slug stays as it was.
    ///
    /// # Errors
    ///
    /// - [NewsletterDeleted] if the Newsletter is Deleted.
    pub fn rename(&mut self, name: NewsletterName) -> Result<(), NewsletterDeleted> {
        self.ensure_not_deleted()?;
        self.name = name;
        Ok(())
    }

    /// # Errors
    ///
    /// - [NewsletterDeleted] if the Newsletter is Deleted.
    pub fn describe(&mut self, description: Description) -> Result<(), NewsletterDeleted> {
        self.ensure_not_deleted()?;
        self.description = description;
        Ok(())
    }

    /// Delete the Newsletter, from any other status, remembering that status for Restore.
    ///
    /// # Errors
    ///
    /// - [AlreadyDeleted] if the Newsletter is already Deleted. Its Restore Window is not
    ///   restarted.
    pub fn delete(&mut self, by: AccountId, now: DateTime<Utc>) -> Result<(), AlreadyDeleted> {
        if self.status == NewsletterStatus::Deleted {
            return Err(AlreadyDeleted);
        }
        self.status_before_delete = Some(self.status);
        self.status = NewsletterStatus::Deleted;
        self.deleted = Some(Stamp { at: now, by });
        Ok(())
    }

    /// Bring a Deleted Newsletter back to the status it had when it was Deleted.
    ///
    /// # Errors
    ///
    /// - [RestoreRefused::NotDeleted] if the Newsletter is not Deleted.
    /// - [RestoreRefused::PermanentlyDeleted] if its Restore Window has passed at `now`.
    pub fn restore(
        &mut self,
        now: DateTime<Utc>,
        window: &RestoreWindow,
    ) -> Result<(), RestoreRefused> {
        if self.status != NewsletterStatus::Deleted {
            return Err(RestoreRefused::NotDeleted);
        }
        if self.is_permanently_deleted(now, window) {
            return Err(RestoreRefused::PermanentlyDeleted);
        }
        self.status = self.restores_to();
        self.status_before_delete = None;
        self.deleted = None;
        Ok(())
    }

    /// The status [Self::restore] returns a Deleted Newsletter to. `status_before_delete` is
    /// always set while Deleted; should it be missing, the Newsletter goes back to Published if it
    /// was ever Published and to Draft if not, as before the status was recorded.
    pub fn restores_to(&self) -> NewsletterStatus {
        self.status_before_delete
            .unwrap_or(if self.published.is_some() {
                NewsletterStatus::Published
            } else {
                NewsletterStatus::Draft
            })
    }

    /// Whether this is a Deleted Newsletter whose Restore Window, counted from its deletion, has
    /// passed at `now`.
    pub fn is_permanently_deleted(&self, now: DateTime<Utc>, window: &RestoreWindow) -> bool {
        self.restorable_until(window)
            .is_some_and(|closes_at| now >= closes_at)
    }

    /// When the Restore Window closes, for a Deleted Newsletter.
    pub fn restorable_until(&self, window: &RestoreWindow) -> Option<DateTime<Utc>> {
        self.deleted
            .as_ref()
            .map(|deleted| window.closes_at(&deleted.at))
    }

    /// Set, or with `None` remove, the Icon or Banner. Returns the key it replaced.
    ///
    /// # Errors
    ///
    /// - [NewsletterDeleted] if the Newsletter is Deleted.
    pub fn set_image(
        &mut self,
        kind: ImageKind,
        key: Option<ObjectKey>,
    ) -> Result<Option<ObjectKey>, NewsletterDeleted> {
        self.ensure_not_deleted()?;
        let slot = match kind {
            ImageKind::Icon => &mut self.icon,
            ImageKind::Banner => &mut self.banner,
        };
        Ok(std::mem::replace(slot, key))
    }

    fn ensure_not_deleted(&self) -> Result<(), NewsletterDeleted> {
        if self.status == NewsletterStatus::Deleted {
            Err(NewsletterDeleted)
        } else {
            Ok(())
        }
    }

    pub fn id(&self) -> &NewsletterId {
        &self.id
    }

    pub fn name(&self) -> &NewsletterName {
        &self.name
    }

    pub fn slug(&self) -> &Slug {
        &self.slug
    }

    pub fn description(&self) -> &Description {
        &self.description
    }

    pub fn created_by(&self) -> &AccountId {
        &self.created_by
    }

    pub fn owner_id(&self) -> &AccountId {
        &self.owner_id
    }

    pub fn status(&self) -> NewsletterStatus {
        self.status
    }

    pub fn status_before_delete(&self) -> Option<NewsletterStatus> {
        self.status_before_delete
    }

    pub fn published(&self) -> Option<&Stamp> {
        self.published.as_ref()
    }

    pub fn deleted(&self) -> Option<&Stamp> {
        self.deleted.as_ref()
    }

    pub fn icon(&self) -> Option<&ObjectKey> {
        self.icon.as_ref()
    }

    pub fn banner(&self) -> Option<&ObjectKey> {
        self.banner.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AlreadyDeleted, Newsletter, NewsletterDeleted, Publication, RestoreRefused, Unpublish,
        UnpublishRefused,
    };
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::image_kind::ImageKind;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::object_key::ObjectKey;
    use crate::domain::newsletter::values::restore_window::RestoreWindow;
    use crate::domain::newsletter::values::slug::Slug;
    use crate::domain::shared::ids::AccountId;
    use chrono::{TimeDelta, Utc};
    use claims::{assert_err_eq, assert_ok, assert_ok_eq};

    fn window() -> RestoreWindow {
        RestoreWindow::from_days(30).unwrap()
    }

    fn name(raw: &str) -> NewsletterName {
        NewsletterName::new(raw).unwrap()
    }

    fn draft() -> Newsletter {
        let name = name("Weekly Rust");
        let slug = Slug::from_name(&name);
        Newsletter::draft(
            name,
            slug,
            Description::new("Rust news").unwrap(),
            AccountId::new(),
        )
    }

    fn key(raw: &str) -> ObjectKey {
        ObjectKey::new(raw.to_string()).unwrap()
    }

    #[test]
    fn a_new_newsletter_is_a_draft() {
        let creator = AccountId::new();
        let name = name("Weekly Rust");
        let newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Rust news").unwrap(),
            creator,
        );

        assert_eq!(newsletter.status(), NewsletterStatus::Draft);
        assert_eq!(newsletter.name(), &name);
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        assert_eq!(newsletter.created_by(), &creator);
        assert_eq!(newsletter.owner_id(), &creator);
        assert_eq!(newsletter.status_before_delete(), None);
        assert_eq!(newsletter.published(), None);
        assert_eq!(newsletter.deleted(), None);
        assert_eq!(newsletter.icon(), None);
        assert_eq!(newsletter.banner(), None);
    }

    #[test]
    fn publishing_makes_a_draft_published() {
        let mut newsletter = draft();
        let admin = AccountId::new();
        let now = Utc::now();

        assert_ok_eq!(
            newsletter.publish(admin, now),
            Publication::Published { republish: false }
        );

        assert_eq!(newsletter.status(), NewsletterStatus::Published);
        let stamp = newsletter.published().unwrap();
        assert_eq!((stamp.at, stamp.by), (now, admin));
    }

    #[test]
    fn publishing_twice_reports_already_published() {
        let mut newsletter = draft();
        let now = Utc::now();
        assert_ok!(newsletter.publish(AccountId::new(), now));
        let published = newsletter.clone();

        assert_ok_eq!(
            newsletter.publish(AccountId::new(), now + TimeDelta::hours(1)),
            Publication::AlreadyPublished
        );

        assert_eq!(newsletter, published);
    }

    #[test]
    fn renaming_keeps_the_slug() {
        let mut newsletter = draft();

        assert_ok!(newsletter.rename(name("Fortnightly Rust")));
        assert_ok!(newsletter.describe(Description::new("Less often").unwrap()));

        assert_eq!(newsletter.name().as_ref(), "Fortnightly Rust");
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        assert_eq!(newsletter.description().as_ref(), "Less often");
    }

    #[test]
    fn a_deleted_newsletter_cannot_be_published_renamed_or_given_an_image() {
        let mut newsletter = draft();
        assert_ok!(newsletter.delete(AccountId::new(), Utc::now()));

        assert_err_eq!(
            newsletter.publish(AccountId::new(), Utc::now()),
            NewsletterDeleted
        );
        assert_err_eq!(newsletter.rename(name("Other")), NewsletterDeleted);
        assert_err_eq!(
            newsletter.describe(Description::new("Other").unwrap()),
            NewsletterDeleted
        );
        assert_err_eq!(
            newsletter.set_image(ImageKind::Icon, Some(key("a"))),
            NewsletterDeleted
        );
        assert_eq!(newsletter.status(), NewsletterStatus::Deleted);
        assert_eq!(newsletter.icon(), None);
    }

    #[test]
    fn deleting_records_who_and_when() {
        let mut newsletter = draft();
        let admin = AccountId::new();
        let now = Utc::now();

        assert_ok!(newsletter.delete(admin, now));

        assert_eq!(newsletter.status(), NewsletterStatus::Deleted);
        let stamp = newsletter.deleted().unwrap();
        assert_eq!((stamp.at, stamp.by), (now, admin));
    }

    #[test]
    fn deleting_twice_is_refused() {
        let mut newsletter = draft();
        let now = Utc::now();
        assert_ok!(newsletter.delete(AccountId::new(), now));
        let deleted = newsletter.clone();

        assert_err_eq!(
            newsletter.delete(AccountId::new(), now + TimeDelta::days(1)),
            AlreadyDeleted
        );

        assert_eq!(newsletter, deleted);
    }

    #[test]
    fn restoring_a_published_newsletter_returns_it_published() {
        let mut newsletter = draft();
        let now = Utc::now();
        assert_ok!(newsletter.publish(AccountId::new(), now));
        assert_ok!(newsletter.delete(AccountId::new(), now));

        assert_ok!(newsletter.restore(now + TimeDelta::days(1), &window()));

        assert_eq!(newsletter.status(), NewsletterStatus::Published);
        assert_eq!(newsletter.deleted(), None);
        assert!(newsletter.published().is_some());
    }

    #[test]
    fn restoring_a_draft_returns_it_a_draft() {
        let mut newsletter = draft();
        let now = Utc::now();
        assert_ok!(newsletter.delete(AccountId::new(), now));

        assert_ok!(newsletter.restore(now + TimeDelta::days(1), &window()));

        assert_eq!(newsletter.status(), NewsletterStatus::Draft);
        assert_eq!(newsletter.deleted(), None);
    }

    #[test]
    fn restoring_at_the_window_boundary_is_refused_one_second_before_is_allowed() {
        let deleted_at = Utc::now();
        let closes = deleted_at + TimeDelta::days(30);
        let deleted = {
            let mut newsletter = draft();
            assert_ok!(newsletter.delete(AccountId::new(), deleted_at));
            newsletter
        };
        assert_eq!(deleted.restorable_until(&window()), Some(closes));

        let mut just_before = deleted.clone();
        let one_second_before = closes - TimeDelta::seconds(1);
        assert!(!just_before.is_permanently_deleted(one_second_before, &window()));
        assert_ok!(just_before.restore(one_second_before, &window()));

        let mut at_boundary = deleted;
        assert!(at_boundary.is_permanently_deleted(closes, &window()));
        assert_err_eq!(
            at_boundary.restore(closes, &window()),
            RestoreRefused::PermanentlyDeleted
        );
        assert_eq!(at_boundary.status(), NewsletterStatus::Deleted);
    }

    #[test]
    fn restoring_a_live_newsletter_is_not_deleted() {
        let mut newsletter = draft();

        assert_err_eq!(
            newsletter.restore(Utc::now(), &window()),
            RestoreRefused::NotDeleted
        );
        assert!(!newsletter.is_permanently_deleted(Utc::now(), &window()));
        assert_eq!(newsletter.restorable_until(&window()), None);
    }

    #[test]
    fn setting_an_image_returns_the_replaced_key() {
        let mut newsletter = draft();

        assert_ok_eq!(newsletter.set_image(ImageKind::Icon, Some(key("a"))), None);
        assert_ok_eq!(
            newsletter.set_image(ImageKind::Icon, Some(key("b"))),
            Some(key("a"))
        );
        assert_ok_eq!(
            newsletter.set_image(ImageKind::Banner, Some(key("c"))),
            None
        );
        assert_ok_eq!(newsletter.set_image(ImageKind::Icon, None), Some(key("b")));

        assert_eq!(newsletter.icon(), None);
        assert_eq!(newsletter.banner(), Some(&key("c")));
    }

    fn published() -> Newsletter {
        let mut newsletter = draft();
        assert_ok!(newsletter.publish(AccountId::new(), Utc::now()));
        newsletter
    }

    #[test]
    fn unpublishing_a_published_newsletter_keeps_its_publication() {
        let mut newsletter = published();
        let stamp = *newsletter.published().unwrap();

        assert_ok_eq!(newsletter.unpublish(), Unpublish::Done);

        assert_eq!(newsletter.status(), NewsletterStatus::Unpublished);
        assert_eq!(newsletter.published(), Some(&stamp));
    }

    #[test]
    fn unpublishing_twice_is_already_unpublished() {
        let mut newsletter = published();
        assert_ok!(newsletter.unpublish());
        let unpublished = newsletter.clone();

        assert_ok_eq!(newsletter.unpublish(), Unpublish::AlreadyUnpublished);

        assert_eq!(newsletter, unpublished);
    }

    #[test]
    fn unpublishing_a_draft_or_a_deleted_newsletter_is_refused() {
        let mut newsletter = draft();
        assert_err_eq!(newsletter.unpublish(), UnpublishRefused::NotPublished);
        assert_eq!(newsletter.status(), NewsletterStatus::Draft);

        let mut deleted = published();
        assert_ok!(deleted.delete(AccountId::new(), Utc::now()));
        assert_err_eq!(deleted.unpublish(), UnpublishRefused::Deleted);
        assert_eq!(deleted.status(), NewsletterStatus::Deleted);
    }

    #[test]
    fn republishing_reports_republish_and_restamps() {
        let mut newsletter = published();
        assert_ok!(newsletter.unpublish());
        let admin = AccountId::new();
        let later = Utc::now() + TimeDelta::hours(1);

        assert_ok_eq!(
            newsletter.publish(admin, later),
            Publication::Published { republish: true }
        );

        assert_eq!(newsletter.status(), NewsletterStatus::Published);
        let stamp = newsletter.published().unwrap();
        assert_eq!((stamp.at, stamp.by), (later, admin));
    }

    #[test]
    fn deleting_records_the_status_it_had() {
        for (mut newsletter, before) in [
            (draft(), NewsletterStatus::Draft),
            (published(), NewsletterStatus::Published),
            (
                {
                    let mut n = published();
                    assert_ok!(n.unpublish());
                    n
                },
                NewsletterStatus::Unpublished,
            ),
        ] {
            assert_ok!(newsletter.delete(AccountId::new(), Utc::now()));
            assert_eq!(newsletter.status_before_delete(), Some(before));
        }
    }

    #[test]
    fn restoring_an_unpublished_newsletter_returns_it_unpublished() {
        let mut newsletter = published();
        assert_ok!(newsletter.unpublish());
        let now = Utc::now();
        assert_ok!(newsletter.delete(AccountId::new(), now));

        assert_ok!(newsletter.restore(now + TimeDelta::days(1), &window()));

        assert_eq!(newsletter.status(), NewsletterStatus::Unpublished);
        assert_eq!(newsletter.status_before_delete(), None);
        assert_eq!(newsletter.deleted(), None);
    }

    #[test]
    fn an_unpublished_newsletter_can_be_edited_and_given_images() {
        let mut newsletter = published();
        assert_ok!(newsletter.unpublish());

        assert_ok!(newsletter.rename(name("Quiet Rust")));
        assert_ok_eq!(newsletter.set_image(ImageKind::Icon, Some(key("a"))), None);
    }
}
