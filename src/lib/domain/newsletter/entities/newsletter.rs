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
    status: NewsletterStatus,
    /// Set when Published and kept after that, including while Deleted, so that Restore can tell
    /// a deleted Draft from a deleted Published Newsletter.
    published: Option<Stamp>,
    /// Set while Deleted, cleared on Restore.
    deleted: Option<Stamp>,
    icon: Option<ObjectKey>,
    banner: Option<ObjectKey>,
}

/// What [`Newsletter::publish`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publication {
    Published,
    AlreadyPublished,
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
    /// What creating a Newsletter produces: a Draft with a new identity.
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
            NewsletterStatus::Draft,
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
        status: NewsletterStatus,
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
            status,
            published,
            deleted,
            icon,
            banner,
        }
    }

    /// Make a Draft Published. It happens once: publishing a Published Newsletter changes nothing.
    ///
    /// # Errors
    ///
    /// - [NewsletterDeleted] if the Newsletter is Deleted.
    pub fn publish(
        &mut self,
        by: AccountId,
        now: DateTime<Utc>,
    ) -> Result<Publication, NewsletterDeleted> {
        match self.status {
            NewsletterStatus::Deleted => Err(NewsletterDeleted),
            NewsletterStatus::Published => Ok(Publication::AlreadyPublished),
            NewsletterStatus::Draft => {
                self.status = NewsletterStatus::Published;
                self.published = Some(Stamp { at: now, by });
                Ok(Publication::Published)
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

    /// # Errors
    ///
    /// - [AlreadyDeleted] if the Newsletter is already Deleted. Its Restore Window is not
    ///   restarted.
    pub fn delete(&mut self, by: AccountId, now: DateTime<Utc>) -> Result<(), AlreadyDeleted> {
        if self.status == NewsletterStatus::Deleted {
            return Err(AlreadyDeleted);
        }
        self.status = NewsletterStatus::Deleted;
        self.deleted = Some(Stamp { at: now, by });
        Ok(())
    }

    /// Bring a Deleted Newsletter back, Published if it ever was and a Draft if not.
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
        self.status = if self.published.is_some() {
            NewsletterStatus::Published
        } else {
            NewsletterStatus::Draft
        };
        self.deleted = None;
        Ok(())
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

    pub fn status(&self) -> NewsletterStatus {
        self.status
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
    use super::{AlreadyDeleted, Newsletter, NewsletterDeleted, Publication, RestoreRefused};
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

        assert_ok_eq!(newsletter.publish(admin, now), Publication::Published);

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
}
