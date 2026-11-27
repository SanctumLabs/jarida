use thiserror::Error;

/// Where a Publisher Profile is in review. Kept on the Profile, apart from the Account Status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewStatus {
    /// Signed up; the Profile was never sent for review.
    NotSubmitted,
    /// First review requested.
    AwaitingReview,
    /// An Admin approved it. May publish.
    Verified,
    /// An Admin rejected it, with a reason. Drafts only.
    Rejected,
    /// Was Verified, then changed legal name or organisation. Live Newsletters stay live.
    AwaitingReReview,
    /// An Admin suspended the Publisher, with a reason. Read-only.
    Suspended,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "{0} is not a review status; expected not_submitted, awaiting_review, verified, rejected, \
     awaiting_re_review or suspended"
)]
pub struct ReviewStatusError(String);

impl ReviewStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReviewStatus::NotSubmitted => "not_submitted",
            ReviewStatus::AwaitingReview => "awaiting_review",
            ReviewStatus::Verified => "verified",
            ReviewStatus::Rejected => "rejected",
            ReviewStatus::AwaitingReReview => "awaiting_re_review",
            ReviewStatus::Suspended => "suspended",
        }
    }

    /// Publish or republish a Newsletter.
    pub fn may_publish(&self) -> bool {
        matches!(self, ReviewStatus::Verified)
    }

    /// Unpublish a Newsletter. Taking content down is always safe, so every Publisher but a
    /// Suspended one may, whether or not they may Publish.
    pub fn may_unpublish(&self) -> bool {
        !matches!(self, ReviewStatus::Suspended)
    }

    /// Any write at all. A Suspended Publisher is read-only.
    pub fn may_write(&self) -> bool {
        !matches!(self, ReviewStatus::Suspended)
    }

    /// Whether an Admin has reviewed the Publisher and found them acceptable: Verified, or
    /// Awaiting Re-review after an edit since. Not Submitted, Awaiting Review and Rejected
    /// Publishers are unreviewed; a Suspended one is neither.
    pub fn is_reviewed(&self) -> bool {
        matches!(
            self,
            ReviewStatus::Verified | ReviewStatus::AwaitingReReview
        )
    }

    /// Upload an Icon or Banner. Only a reviewed Publisher may, so the service hosts no images
    /// for someone no Admin has looked at. Removing one is any write.
    pub fn may_upload_images(&self) -> bool {
        self.is_reviewed()
    }
}

impl TryFrom<&str> for ReviewStatus {
    type Error = ReviewStatusError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "not_submitted" => Ok(ReviewStatus::NotSubmitted),
            "awaiting_review" => Ok(ReviewStatus::AwaitingReview),
            "verified" => Ok(ReviewStatus::Verified),
            "rejected" => Ok(ReviewStatus::Rejected),
            "awaiting_re_review" => Ok(ReviewStatus::AwaitingReReview),
            "suspended" => Ok(ReviewStatus::Suspended),
            other => Err(ReviewStatusError(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReviewStatus::{self, *};
    use claims::assert_err;

    const ALL: [ReviewStatus; 6] = [
        NotSubmitted,
        AwaitingReview,
        Verified,
        Rejected,
        AwaitingReReview,
        Suspended,
    ];

    #[test]
    fn review_statuses_round_trip_as_text() {
        let names = [
            "not_submitted",
            "awaiting_review",
            "verified",
            "rejected",
            "awaiting_re_review",
            "suspended",
        ];
        for (status, name) in ALL.into_iter().zip(names) {
            assert_eq!(status.as_str(), name);
            assert_eq!(ReviewStatus::try_from(name).unwrap(), status);
        }
    }

    #[test]
    fn unknown_review_statuses_are_refused() {
        assert_err!(ReviewStatus::try_from("Verified"));
        assert_err!(ReviewStatus::try_from("pending"));
    }

    #[test]
    fn publishing_rights_follow_the_table() {
        // (status, publish, unpublish, write, reviewed). Only a reviewed Publisher may upload
        // images.
        let table = [
            (NotSubmitted, false, true, true, false),
            (AwaitingReview, false, true, true, false),
            (Verified, true, true, true, true),
            (Rejected, false, true, true, false),
            (AwaitingReReview, false, true, true, true),
            (Suspended, false, false, false, false),
        ];
        assert_eq!(table.len(), ALL.len());
        for (status, publish, unpublish, write, reviewed) in table {
            assert_eq!(status.may_publish(), publish, "publish {status:?}");
            assert_eq!(status.may_unpublish(), unpublish, "unpublish {status:?}");
            assert_eq!(status.may_write(), write, "write {status:?}");
            assert_eq!(status.is_reviewed(), reviewed, "reviewed {status:?}");
            assert_eq!(status.may_upload_images(), reviewed, "images {status:?}");
        }
    }
}
