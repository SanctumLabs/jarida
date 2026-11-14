use std::num::NonZeroUsize;
use std::sync::Arc;

use anyhow::Context;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use tokio::sync::Semaphore;

use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::values::{Password, PasswordHash};

/// `Argon2PasswordHasher` hashes Passwords with argon2id at a configured cost. The work runs on
/// the blocking thread pool so it never stalls the async executor.
///
/// Every job holds the configured memory while it runs and login is unauthenticated, so at most
/// `max_concurrent` jobs run at once, across every clone; the others wait for a turn. A burst of
/// logins then queues instead of taking all the memory there is.
#[derive(Clone)]
pub struct Argon2PasswordHasher {
    params: Params,
    /// A real hash made at the same cost, checked when there is no Account so that the time
    /// taken is the same. Built once, at construction.
    dummy_hash: Arc<str>,
    /// One permit per job that may run at once, shared by every clone.
    permits: Arc<Semaphore>,
}

impl std::fmt::Debug for Argon2PasswordHasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Argon2PasswordHasher")
            .finish_non_exhaustive()
    }
}

impl Argon2PasswordHasher {
    /// Build a hasher with the given cost, and its dummy hash, that runs at most
    /// `max_concurrent` hashes and checks at once.
    pub fn new(
        memory_kib: u32,
        iterations: u32,
        parallelism: u32,
        max_concurrent: NonZeroUsize,
    ) -> anyhow::Result<Self> {
        let params = Params::new(memory_kib, iterations, parallelism, None)
            .map_err(|e| anyhow::anyhow!("invalid argon2 parameters: {e}"))?;
        let dummy_hash = hash_with(&params, b"jarida dummy password")?.into();
        Ok(Self {
            params,
            dummy_hash,
            permits: Arc::new(Semaphore::new(max_concurrent.get())),
        })
    }

    /// Run `job` on the blocking thread pool once a permit is free. The job keeps its permit
    /// until it finishes, even if the caller stops waiting for it.
    async fn run_blocking<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> anyhow::Result<T> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .context("the password hashing permits were closed")?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            job()
        })
        .await
        .context("password hashing task failed")
    }
}

fn argon2(params: &Params) -> Argon2<'static> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone())
}

fn hash_with(params: &Params, password: &[u8]) -> anyhow::Result<String> {
    let hash = argon2(params)
        .hash_password(password)
        .map_err(|e| anyhow::anyhow!("failed to hash password: {e}"))?;
    Ok(hash.to_string())
}

impl PasswordHasherPort for Argon2PasswordHasher {
    async fn hash(&self, password: &Password) -> Result<PasswordHash, anyhow::Error> {
        let params = self.params.clone();
        let password = password.expose().to_owned();
        let phc = self
            .run_blocking(move || hash_with(&params, password.as_bytes()))
            .await??;
        Ok(PasswordHash::new(phc))
    }

    async fn verify(
        &self,
        password: &Password,
        hash: Option<&PasswordHash>,
    ) -> Result<bool, anyhow::Error> {
        let params = self.params.clone();
        let password = password.expose().to_owned();
        let (phc, expected): (String, bool) = match hash {
            Some(hash) => (hash.as_ref().to_owned(), true),
            None => (self.dummy_hash.to_string(), false),
        };
        self.run_blocking(move || {
            match argon2(&params).verify_password(password.as_bytes(), phc.as_str()) {
                Ok(()) => Ok(expected),
                Err(argon2::password_hash::Error::PasswordInvalid) => Ok(false),
                Err(e) => Err(anyhow::anyhow!("failed to verify password: {e}")),
            }
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(raw: &str) -> Password {
        Password::new(raw).unwrap()
    }

    fn cheap() -> Argon2PasswordHasher {
        cheap_with_at_most(4)
    }

    fn cheap_with_at_most(max_concurrent: usize) -> Argon2PasswordHasher {
        Argon2PasswordHasher::new(8, 1, 1, NonZeroUsize::new(max_concurrent).unwrap()).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn at_most_max_concurrent_jobs_run_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let hasher = cheap_with_at_most(2);
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        let mut jobs = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let (hasher, running, peak) = (hasher.clone(), running.clone(), peak.clone());
            jobs.spawn(async move {
                hasher
                    .run_blocking(move || {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
                    .unwrap()
            });
        }
        jobs.join_all().await;

        assert_eq!(peak.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_hash_verifies_its_password() {
        let hasher = cheap();
        let hash = hasher
            .hash(&password("correct horse battery"))
            .await
            .unwrap();
        assert!(
            hasher
                .verify(&password("correct horse battery"), Some(&hash))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_hash_refuses_another_password() {
        let hasher = cheap();
        let hash = hasher
            .hash(&password("correct horse battery"))
            .await
            .unwrap();
        assert!(
            !hasher
                .verify(&password("wrong horse battery!"), Some(&hash))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn the_hash_is_argon2id_with_the_configured_cost() {
        let hasher = Argon2PasswordHasher::new(65536, 3, 4, NonZeroUsize::MIN).unwrap();
        let hash = hasher
            .hash(&password("correct horse battery"))
            .await
            .unwrap();
        assert!(
            hash.as_ref().starts_with("$argon2id$v=19$m=65536,t=3,p=4$"),
            "unexpected hash prefix"
        );
    }

    #[tokio::test]
    async fn verifying_without_a_hash_is_false() {
        let hasher = cheap();
        assert!(
            !hasher
                .verify(&password("correct horse battery"), None)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_malformed_stored_hash_is_an_error() {
        let hasher = cheap();
        let result = hasher
            .verify(
                &password("correct horse battery"),
                Some(&PasswordHash::new("not a phc string".to_string())),
            )
            .await;
        assert!(result.is_err());
    }
}
