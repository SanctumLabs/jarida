use anyhow::bail;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use std::num::NonZeroUsize;

/// Argon2id cost parameters for Admin passwords.
#[derive(Debug, Deserialize, Clone)]
pub struct PasswordHashingSettings {
    /// Memory in KiB.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub memory_cost: u32,
    /// Iterations.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub time_cost: u32,
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub parallelism: u32,
    /// How many hashes and checks may run at once. Each holds `memory_cost` KiB while it runs,
    /// so this bounds the memory that a burst of logins can take; the rest wait their turn.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub max_concurrent: u32,
}

impl PasswordHashingSettings {
    /// Returns `max_concurrent`, or an error when it is 0: no hash or check could ever run.
    pub fn max_concurrent(&self) -> anyhow::Result<NonZeroUsize> {
        match usize::try_from(self.max_concurrent)
            .ok()
            .and_then(NonZeroUsize::new)
        {
            Some(max) => Ok(max),
            None => bail!("password_hashing.max_concurrent must be at least 1"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(max_concurrent: u32) -> PasswordHashingSettings {
        PasswordHashingSettings {
            memory_cost: 65536,
            time_cost: 3,
            parallelism: 4,
            max_concurrent,
        }
    }

    #[test]
    fn a_max_concurrent_of_0_is_refused() {
        let err = settings(0).max_concurrent().unwrap_err();
        assert_eq!(
            err.to_string(),
            "password_hashing.max_concurrent must be at least 1"
        );
    }

    #[test]
    fn a_max_concurrent_of_1_or_more_is_accepted() {
        assert_eq!(settings(1).max_concurrent().unwrap().get(), 1);
        assert_eq!(settings(4).max_concurrent().unwrap().get(), 4);
    }
}
