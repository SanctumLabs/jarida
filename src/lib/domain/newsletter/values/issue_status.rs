use std::fmt::{Display, Formatter};
use thiserror::Error;

/// Where an Issue is in its life. Cancelled is final, and a Sent Issue can only become Cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueStatus {
    /// Being written; editable, and sent to no one.
    Draft,
    /// Send happened: its Issue Emails are being recorded and delivered.
    Sending,
    /// Every Issue Email owed for it has been recorded. They may still be on their way.
    Sent,
    /// Stopped while Sending, or once Sent; Issue Emails not yet delivered are Discarded.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not an issue status")]
pub struct IssueStatusError(String);

impl IssueStatus {
    pub const ALL: [IssueStatus; 4] = [
        IssueStatus::Draft,
        IssueStatus::Sending,
        IssueStatus::Sent,
        IssueStatus::Cancelled,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            IssueStatus::Draft => "draft",
            IssueStatus::Sending => "sending",
            IssueStatus::Sent => "sent",
            IssueStatus::Cancelled => "cancelled",
        }
    }
}

impl TryFrom<&str> for IssueStatus {
    type Error = IssueStatusError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == raw)
            .ok_or_else(|| IssueStatusError(raw.to_string()))
    }
}

impl Display for IssueStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::IssueStatus;
    use claims::assert_err;

    #[test]
    fn round_trips_through_its_string_form() {
        for status in IssueStatus::ALL {
            assert_eq!(IssueStatus::try_from(status.as_str()), Ok(status));
        }
        assert_err!(IssueStatus::try_from("published"));
    }
}
