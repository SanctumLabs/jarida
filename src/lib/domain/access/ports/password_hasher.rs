use crate::domain::access::values::{Password, PasswordHash};

/// `PasswordHasherPort` hashes Passwords and checks them against stored hashes.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait PasswordHasherPort: Send + Sync + Clone + 'static {
    /// Asynchronously hash `password`.
    fn hash(
        &self,
        password: &Password,
    ) -> impl Future<Output = Result<PasswordHash, anyhow::Error>> + Send;

    /// Asynchronously check `password` against `hash`. With no hash, MUST still do the work of
    /// checking against a fixed dummy hash and return `false`, so that the time taken does not
    /// reveal that there is no Account.
    fn verify(
        &self,
        password: &Password,
        hash: Option<&PasswordHash>,
    ) -> impl Future<Output = Result<bool, anyhow::Error>> + Send;
}
