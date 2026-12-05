use thiserror::Error;

/// How many times an Issue has been changed, counting its writing as the first. Every change
/// that is stored makes the next one, so a caller that read version `n` can say "change it only
/// if it is still `n`" and never overwrite a change it did not see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IssueVersion(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("an issue version is a whole number from 1")]
pub struct IssueVersionError;

impl IssueVersion {
    /// The version of a newly written Issue.
    pub const FIRST: Self = Self(1);

    pub fn new(raw: u64) -> Result<Self, IssueVersionError> {
        if raw == 0 {
            return Err(IssueVersionError);
        }
        Ok(Self(raw))
    }

    /// The version a change makes.
    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{IssueVersion, IssueVersionError};

    #[test]
    fn starts_at_one_and_counts_up() {
        assert_eq!(IssueVersion::FIRST.get(), 1);
        assert_eq!(IssueVersion::FIRST.next(), IssueVersion::new(2).unwrap());
        assert_eq!(IssueVersion::new(0), Err(IssueVersionError));
    }
}
