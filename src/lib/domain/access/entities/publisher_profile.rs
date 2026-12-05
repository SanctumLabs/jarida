use crate::domain::access::values::{
    Country, DisplayName, LegalName, Organisation, PostalAddress, PublisherDescription,
    ReviewStatus, Website,
};
use crate::domain::shared::ids::AccountId;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// What a Publisher tells the Admins about themselves, and where it is in review. One per
/// Publisher Account.
///
/// Fields are public so storage can rebuild a Profile; changes that move the Review Status go
/// through the methods below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherProfile {
    pub account_id: AccountId,
    pub display_name: DisplayName,
    pub legal_name: Option<LegalName>,
    pub organisation: Option<Organisation>,
    pub website: Option<Website>,
    pub description: Option<PublisherDescription>,
    pub country: Option<Country>,
    /// Printed in the footer of every Issue Email. Required for review, and to Send.
    pub postal_address: Option<PostalAddress>,
    pub review_status: ReviewStatus,
    /// Where to return to on reinstate. Set only while Suspended.
    pub status_before_suspend: Option<ReviewStatus>,
    /// A legal name or organisation changed while Suspended, so reinstating awaits re-review.
    pub re_review_pending: bool,
    /// When review was last requested.
    pub review_requested_at: Option<DateTime<Utc>>,
    /// How many times the Profile was stored: 0 when new, and one more on every save. A save
    /// names the version it read, so a write made from an out-of-date Profile is refused.
    pub version: u64,
}

/// What to do with an optional field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change<T> {
    #[default]
    Keep,
    Set(T),
    Clear,
}

/// The fields a Publisher edits. `None` or `Keep` leaves a field as it is. The display name,
/// legal name and description can be replaced but not cleared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileChanges {
    pub display_name: Option<DisplayName>,
    pub legal_name: Option<LegalName>,
    pub organisation: Change<Organisation>,
    pub website: Change<Website>,
    pub description: Option<PublisherDescription>,
    pub country: Change<Country>,
    pub postal_address: Option<PostalAddress>,
}

/// What an update did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileUpdate {
    /// Names of the fields whose value changed, never the values (the legal name is personal data).
    pub changed_fields: Vec<&'static str>,
    /// The update moved a Verified Profile to awaiting re-review.
    pub re_review: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReviewRefused {
    #[error("review can only be requested before a first submission or after a rejection")]
    WrongStatus,

    #[error("these fields are needed for review: {}", .0.join(", "))]
    Missing(Vec<&'static str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a profile that is {} cannot do that", .0.as_str())]
pub struct WrongStatus(pub ReviewStatus);

/// Replaces `field` with `new` when `new` is given and differs, and says whether it did.
fn set<T: PartialEq>(field: &mut Option<T>, new: Option<T>) -> bool {
    match new {
        Some(value) if field.as_ref() != Some(&value) => {
            *field = Some(value);
            true
        }
        _ => false,
    }
}

/// Applies a [`Change`] to `field`, and says whether the value changed.
fn apply<T: PartialEq>(field: &mut Option<T>, change: Change<T>) -> bool {
    match change {
        Change::Keep => false,
        Change::Set(value) => set(field, Some(value)),
        Change::Clear => field.take().is_some(),
    }
}

impl PublisherProfile {
    /// A new Profile with only its display name, not yet submitted.
    pub fn new(account_id: AccountId, display_name: DisplayName) -> Self {
        Self {
            account_id,
            display_name,
            legal_name: None,
            organisation: None,
            website: None,
            description: None,
            country: None,
            postal_address: None,
            review_status: ReviewStatus::NotSubmitted,
            status_before_suspend: None,
            re_review_pending: false,
            review_requested_at: None,
            version: 0,
        }
    }

    /// Ready the Profile to be stored over the version it was read at, which it returns: that
    /// is the version the save expects to find.
    pub fn next_version(&mut self) -> u64 {
        let read = self.version;
        self.version = read + 1;
        read
    }

    /// Applies the changes. Only a changed legal name or organisation matters to review: on a
    /// Verified Profile it starts re-review, and on a Suspended one it is remembered for
    /// reinstate. Other fields never move the Review Status. Clearing the organisation counts as
    /// changing it. Starting re-review stamps `review_requested_at` with `now`; while Suspended
    /// the flag is kept only for a Profile that was Verified before the suspension.
    pub fn update(&mut self, changes: ProfileChanges, now: DateTime<Utc>) -> ProfileUpdate {
        let mut changed_fields = Vec::new();
        if let Some(name) = changes.display_name
            && self.display_name != name
        {
            self.display_name = name;
            changed_fields.push("display_name");
        }
        let legal_name = set(&mut self.legal_name, changes.legal_name);
        let organisation = apply(&mut self.organisation, changes.organisation);
        let website = apply(&mut self.website, changes.website);
        let description = set(&mut self.description, changes.description);
        let country = apply(&mut self.country, changes.country);
        let postal_address = set(&mut self.postal_address, changes.postal_address);
        for (changed, name) in [
            (legal_name, "legal_name"),
            (organisation, "organisation"),
            (website, "website"),
            (description, "description"),
            (country, "country"),
            (postal_address, "postal_address"),
        ] {
            if changed {
                changed_fields.push(name);
            }
        }

        let identity_changed = legal_name || organisation;
        let mut re_review = false;
        if identity_changed {
            match self.review_status {
                ReviewStatus::Verified => {
                    self.review_status = ReviewStatus::AwaitingReReview;
                    self.review_requested_at = Some(now);
                    re_review = true;
                }
                ReviewStatus::Suspended
                    if self.status_before_suspend == Some(ReviewStatus::Verified) =>
                {
                    self.re_review_pending = true;
                }
                _ => {}
            }
        }
        ProfileUpdate {
            changed_fields,
            re_review,
        }
    }

    /// Asks for review. Allowed from not submitted or rejected, once the legal name, description
    /// and postal address are filled in.
    pub fn request_review(&mut self, now: DateTime<Utc>) -> Result<(), ReviewRefused> {
        if !matches!(
            self.review_status,
            ReviewStatus::NotSubmitted | ReviewStatus::Rejected
        ) {
            return Err(ReviewRefused::WrongStatus);
        }
        let mut missing = Vec::new();
        if self.legal_name.is_none() {
            missing.push("legal_name");
        }
        if self.description.is_none() {
            missing.push("description");
        }
        if self.postal_address.is_none() {
            missing.push("postal_address");
        }
        if !missing.is_empty() {
            return Err(ReviewRefused::Missing(missing));
        }
        self.review_status = ReviewStatus::AwaitingReview;
        self.review_requested_at = Some(now);
        Ok(())
    }

    /// An Admin approves a Profile that is awaiting review or re-review.
    pub fn verify(&mut self) -> Result<(), WrongStatus> {
        self.decide(ReviewStatus::Verified)
    }

    /// An Admin rejects a Profile that is awaiting review or re-review.
    pub fn reject(&mut self) -> Result<(), WrongStatus> {
        self.decide(ReviewStatus::Rejected)
    }

    fn decide(&mut self, outcome: ReviewStatus) -> Result<(), WrongStatus> {
        match self.review_status {
            ReviewStatus::AwaitingReview | ReviewStatus::AwaitingReReview => {
                self.review_status = outcome;
                Ok(())
            }
            other => Err(WrongStatus(other)),
        }
    }

    /// An Admin suspends a Verified, awaiting re-review or rejected Profile, remembering where
    /// it was.
    pub fn suspend(&mut self) -> Result<(), WrongStatus> {
        match self.review_status {
            status @ (ReviewStatus::Verified
            | ReviewStatus::AwaitingReReview
            | ReviewStatus::Rejected) => {
                self.status_before_suspend = Some(status);
                self.review_status = ReviewStatus::Suspended;
                Ok(())
            }
            other => Err(WrongStatus(other)),
        }
    }

    /// An Admin lifts a suspension. The Profile returns to where it was, or awaits re-review if
    /// its legal name or organisation changed meanwhile.
    pub fn reinstate(&mut self, now: DateTime<Utc>) -> Result<(), WrongStatus> {
        if self.review_status != ReviewStatus::Suspended {
            return Err(WrongStatus(self.review_status));
        }
        self.review_status = if self.re_review_pending {
            // A new re-review starts now; one that was already waiting keeps its place.
            self.review_requested_at = Some(now);
            ReviewStatus::AwaitingReReview
        } else {
            self.status_before_suspend
                .unwrap_or(ReviewStatus::AwaitingReReview)
        };
        self.status_before_suspend = None;
        self.re_review_pending = false;
        Ok(())
    }

    pub fn may_publish(&self) -> bool {
        self.review_status.may_publish()
    }

    pub fn may_unpublish(&self) -> bool {
        self.review_status.may_unpublish()
    }

    pub fn may_write(&self) -> bool {
        self.review_status.may_write()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::access::values::ReviewStatus::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap()
    }

    fn profile() -> PublisherProfile {
        PublisherProfile::new(AccountId::new(), DisplayName::new("Ada Weekly").unwrap())
    }

    fn with_status(status: ReviewStatus) -> PublisherProfile {
        let mut p = profile();
        p.review_status = status;
        p
    }

    fn legal(name: &str) -> LegalName {
        LegalName::new(name).unwrap()
    }

    fn complete() -> PublisherProfile {
        let mut p = profile();
        p.update(
            ProfileChanges {
                legal_name: Some(legal("Ada Lovelace")),
                description: Some(PublisherDescription::new("Maths news").unwrap()),
                postal_address: Some(PostalAddress::new("1 Ngong Road, Nairobi").unwrap()),
                ..Default::default()
            },
            now(),
        );
        p
    }

    fn verified() -> PublisherProfile {
        let mut p = complete();
        p.request_review(now()).unwrap();
        p.verify().unwrap();
        p
    }

    fn legal_change(name: &str) -> ProfileChanges {
        ProfileChanges {
            legal_name: Some(legal(name)),
            ..Default::default()
        }
    }

    #[test]
    fn a_new_profile_is_not_submitted_and_has_only_a_display_name() {
        let p = profile();
        assert_eq!(p.review_status, NotSubmitted);
        assert_eq!(p.display_name.as_ref(), "Ada Weekly");
        assert!(p.legal_name.is_none() && p.description.is_none());
        assert!(!p.re_review_pending);
        assert!(p.status_before_suspend.is_none() && p.review_requested_at.is_none());
    }

    #[test]
    fn update_reports_only_fields_that_changed() {
        let mut p = complete();
        let update = p.update(
            ProfileChanges {
                display_name: Some(DisplayName::new("Ada Weekly").unwrap()),
                legal_name: Some(legal("Ada Lovelace")),
                organisation: Change::Set(Organisation::new("Analytical Engines").unwrap()),
                website: Change::Set(Website::new("https://example.com").unwrap()),
                country: Change::Set(Country::new("GB").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(
            update.changed_fields,
            ["organisation", "website", "country"]
        );
        assert!(!update.re_review);
        assert_eq!(p.country.unwrap().as_ref(), "GB");
    }

    #[test]
    fn requesting_review_needs_legal_name_description_and_postal_address() {
        let mut p = profile();
        assert_eq!(
            p.request_review(now()),
            Err(ReviewRefused::Missing(vec![
                "legal_name",
                "description",
                "postal_address"
            ]))
        );
        p.update(legal_change("Ada Lovelace"), now());
        assert_eq!(
            p.request_review(now()),
            Err(ReviewRefused::Missing(vec![
                "description",
                "postal_address"
            ]))
        );
        p.update(
            ProfileChanges {
                description: Some(PublisherDescription::new("Maths news").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(
            p.request_review(now()),
            Err(ReviewRefused::Missing(vec!["postal_address"]))
        );
        assert_eq!(p.review_status, NotSubmitted);
    }

    #[test]
    fn changing_the_postal_address_never_starts_re_review() {
        let mut p = verified();
        let update = p.update(
            ProfileChanges {
                postal_address: Some(PostalAddress::new("2 Kenyatta Avenue, Nairobi").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(update.changed_fields, ["postal_address"]);
        assert!(!update.re_review);
        assert_eq!(p.review_status, Verified);
    }

    #[test]
    fn requesting_review_moves_to_awaiting_review_and_stamps_the_time() {
        let mut p = complete();
        p.request_review(now()).unwrap();
        assert_eq!(p.review_status, AwaitingReview);
        assert_eq!(p.review_requested_at, Some(now()));
    }

    #[test]
    fn review_can_be_requested_from_not_submitted_or_rejected_only() {
        for status in [
            NotSubmitted,
            AwaitingReview,
            Verified,
            Rejected,
            AwaitingReReview,
            Suspended,
        ] {
            let mut p = complete();
            p.review_status = status;
            let expected_ok = matches!(status, NotSubmitted | Rejected);
            let result = p.request_review(now());
            assert_eq!(result.is_ok(), expected_ok, "{status:?}");
            if !expected_ok {
                assert_eq!(result, Err(ReviewRefused::WrongStatus), "{status:?}");
                assert_eq!(p.review_status, status);
            }
        }
    }

    #[test]
    fn a_wrong_status_is_reported_before_missing_fields() {
        let mut p = with_status(Verified);
        assert_eq!(p.request_review(now()), Err(ReviewRefused::WrongStatus));
    }

    #[test]
    fn a_legal_name_or_organisation_change_on_a_verified_profile_starts_re_review() {
        let mut p = verified();
        let update = p.update(legal_change("Ada King"), now());
        assert_eq!(update.changed_fields, ["legal_name"]);
        assert!(update.re_review);
        assert_eq!(p.review_status, AwaitingReReview);

        let mut p = verified();
        let update = p.update(
            ProfileChanges {
                organisation: Change::Set(Organisation::new("Acme").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert!(update.re_review);
        assert_eq!(p.review_status, AwaitingReReview);
    }

    #[test]
    fn an_unchanged_legal_name_does_not_start_re_review() {
        let mut p = verified();
        let update = p.update(legal_change("Ada Lovelace"), now());
        assert!(update.changed_fields.is_empty() && !update.re_review);
        assert_eq!(p.review_status, Verified);
    }

    #[test]
    fn a_website_change_never_starts_re_review() {
        let mut p = verified();
        let update = p.update(
            ProfileChanges {
                website: Change::Set(Website::new("https://example.com").unwrap()),
                display_name: Some(DisplayName::new("New Name").unwrap()),
                description: Some(PublisherDescription::new("Other").unwrap()),
                country: Change::Set(Country::new("KE").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert!(!update.re_review);
        assert_eq!(p.review_status, Verified);
    }

    #[test]
    fn a_legal_name_change_outside_verified_leaves_the_status_alone() {
        for status in [NotSubmitted, AwaitingReview, Rejected, AwaitingReReview] {
            let mut p = with_status(status);
            let update = p.update(legal_change("Ada King"), now());
            assert!(!update.re_review, "{status:?}");
            assert_eq!(p.review_status, status);
            assert!(!p.re_review_pending);
        }
    }

    #[test]
    fn a_change_while_suspended_sets_re_review_pending() {
        let mut p = verified();
        p.suspend().unwrap();
        let update = p.update(legal_change("Ada King"), now());
        assert!(!update.re_review);
        assert!(p.re_review_pending);
        assert_eq!(p.review_status, Suspended);
    }

    #[test]
    fn other_changes_while_suspended_set_nothing() {
        let mut p = verified();
        p.suspend().unwrap();
        p.update(
            ProfileChanges {
                website: Change::Set(Website::new("https://example.com").unwrap()),
                ..Default::default()
            },
            now(),
        );
        assert!(!p.re_review_pending);
    }

    #[test]
    fn verify_and_reject_work_from_the_two_awaiting_statuses_only() {
        for status in [
            NotSubmitted,
            AwaitingReview,
            Verified,
            Rejected,
            AwaitingReReview,
            Suspended,
        ] {
            let awaiting = matches!(status, AwaitingReview | AwaitingReReview);
            let mut p = with_status(status);
            assert_eq!(p.verify().is_ok(), awaiting, "verify {status:?}");
            if awaiting {
                assert_eq!(p.review_status, Verified);
            } else {
                assert_eq!(p.review_status, status);
            }
            let mut p = with_status(status);
            assert_eq!(p.reject().is_ok(), awaiting, "reject {status:?}");
            if awaiting {
                assert_eq!(p.review_status, Rejected);
            } else {
                assert_eq!(p.review_status, status);
            }
        }
    }

    #[test]
    fn a_wrong_status_error_names_the_current_status() {
        let mut p = with_status(Suspended);
        assert_eq!(p.verify(), Err(WrongStatus(Suspended)));
    }

    #[test]
    fn suspend_is_allowed_from_verified_re_review_and_rejected_only() {
        for status in [
            NotSubmitted,
            AwaitingReview,
            Verified,
            Rejected,
            AwaitingReReview,
            Suspended,
        ] {
            let allowed = matches!(status, Verified | AwaitingReReview | Rejected);
            let mut p = with_status(status);
            assert_eq!(p.suspend().is_ok(), allowed, "{status:?}");
            if allowed {
                assert_eq!(p.review_status, Suspended);
                assert_eq!(p.status_before_suspend, Some(status));
            } else {
                assert_eq!(p.review_status, status);
                assert_eq!(p.status_before_suspend, None);
            }
        }
    }

    #[test]
    fn reinstating_returns_to_the_status_before_suspension() {
        for before in [Verified, Rejected, AwaitingReReview] {
            let mut p = with_status(before);
            p.suspend().unwrap();
            p.reinstate(now()).unwrap();
            assert_eq!(p.review_status, before);
            assert_eq!(p.status_before_suspend, None);
            assert!(!p.re_review_pending);
        }
    }

    #[test]
    fn reinstating_with_re_review_pending_awaits_re_review() {
        let mut p = verified();
        p.suspend().unwrap();
        p.update(legal_change("Ada King"), now());
        p.reinstate(now()).unwrap();
        assert_eq!(p.review_status, AwaitingReReview);
        assert!(!p.re_review_pending);
        assert_eq!(p.status_before_suspend, None);
    }

    #[test]
    fn only_a_suspended_profile_can_be_reinstated() {
        let mut p = verified();
        assert_eq!(p.reinstate(now()), Err(WrongStatus(Verified)));
    }

    fn later() -> DateTime<Utc> {
        now() + chrono::Duration::days(3)
    }

    #[test]
    fn starting_re_review_stamps_the_time_of_the_change() {
        let mut p = verified();
        assert_eq!(p.review_requested_at, Some(now()));
        p.update(legal_change("Ada King"), later());
        assert_eq!(p.review_status, AwaitingReReview);
        assert_eq!(p.review_requested_at, Some(later()));
    }

    #[test]
    fn reinstating_into_re_review_stamps_the_time() {
        let mut p = verified();
        p.suspend().unwrap();
        p.update(legal_change("Ada King"), now());
        p.reinstate(later()).unwrap();
        assert_eq!(p.review_status, AwaitingReReview);
        assert_eq!(p.review_requested_at, Some(later()));
    }

    #[test]
    fn reinstating_to_a_waiting_re_review_keeps_its_place_in_the_queue() {
        let mut p = verified();
        p.update(legal_change("Ada King"), later());
        p.suspend().unwrap();
        p.reinstate(later() + chrono::Duration::days(1)).unwrap();
        assert_eq!(p.review_status, AwaitingReReview);
        assert_eq!(p.review_requested_at, Some(later()));
    }

    #[test]
    fn optional_fields_can_be_cleared() {
        let mut p = complete();
        p.update(
            ProfileChanges {
                organisation: Change::Set(Organisation::new("Acme").unwrap()),
                website: Change::Set(Website::new("https://example.com").unwrap()),
                country: Change::Set(Country::new("GB").unwrap()),
                ..Default::default()
            },
            now(),
        );
        let update = p.update(
            ProfileChanges {
                website: Change::Clear,
                country: Change::Clear,
                ..Default::default()
            },
            now(),
        );
        assert_eq!(update.changed_fields, ["website", "country"]);
        assert!(p.website.is_none() && p.country.is_none() && p.organisation.is_some());
    }

    #[test]
    fn clearing_an_empty_field_changes_nothing() {
        let mut p = complete();
        let update = p.update(
            ProfileChanges {
                organisation: Change::Clear,
                ..Default::default()
            },
            now(),
        );
        assert!(update.changed_fields.is_empty() && !update.re_review);
    }

    #[test]
    fn clearing_the_organisation_on_a_verified_profile_starts_re_review() {
        let mut p = verified();
        p.update(
            ProfileChanges {
                organisation: Change::Set(Organisation::new("Acme").unwrap()),
                ..Default::default()
            },
            now(),
        );
        p.verify().unwrap();
        let update = p.update(
            ProfileChanges {
                organisation: Change::Clear,
                ..Default::default()
            },
            later(),
        );
        assert_eq!(update.changed_fields, ["organisation"]);
        assert!(update.re_review);
        assert_eq!(p.review_status, AwaitingReReview);
        assert!(p.organisation.is_none());
    }

    #[test]
    fn clearing_the_website_or_country_never_starts_re_review() {
        let mut p = verified();
        p.update(
            ProfileChanges {
                website: Change::Set(Website::new("https://example.com").unwrap()),
                country: Change::Set(Country::new("GB").unwrap()),
                ..Default::default()
            },
            now(),
        );
        let update = p.update(
            ProfileChanges {
                website: Change::Clear,
                country: Change::Clear,
                ..Default::default()
            },
            now(),
        );
        assert_eq!(update.changed_fields, ["website", "country"]);
        assert!(!update.re_review);
        assert_eq!(p.review_status, Verified);
    }

    #[test]
    fn a_legal_name_change_while_suspended_from_rejected_is_not_re_review() {
        let mut p = with_status(Rejected);
        p.suspend().unwrap();
        p.update(legal_change("Ada King"), now());
        assert!(!p.re_review_pending);
        p.reinstate(now()).unwrap();
        assert_eq!(p.review_status, Rejected);
    }

    #[test]
    fn a_legal_name_change_while_suspended_from_re_review_keeps_re_review() {
        let mut p = with_status(AwaitingReReview);
        p.suspend().unwrap();
        p.update(legal_change("Ada King"), now());
        assert!(!p.re_review_pending);
        p.reinstate(now()).unwrap();
        assert_eq!(p.review_status, AwaitingReReview);
    }

    #[test]
    fn profile_publishing_rights_follow_its_status() {
        assert!(with_status(Verified).may_publish());
        assert!(!with_status(Suspended).may_write());
        assert!(with_status(Rejected).may_unpublish());
    }
}
