//! Keeps a provider connection alive across transient failures.
//!
//! A cloud storage provider fails for reasons that are not the user's fault:
//! the network drops a connection, the API answers 503 for a moment, or the
//! server asks the client to slow down. Treating any of those as a hard
//! failure makes a working provider look broken, which is exactly what a
//! user must not have to deal with.
//!
//! This module provides the two pieces the adapters need:
//!
//! - [`retry`], which repeats an operation that failed for a transient
//!   reason, backing off between attempts and honouring the server's own
//!   retry hint when there is one.
//! - [`is_transient`], which decides whether a failure is worth repeating at
//!   all. Repeating an authentication failure just wastes time, and repeating
//!   an integrity failure would hide a real problem.
//!
//! Both providers use the same policy, so a Google Drive account and a
//! Telegram chat behave the same way when the network wobbles.

use std::time::Duration;

use crate::ProviderError;

/// How an operation should be repeated when it fails transiently.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// The total number of attempts, including the first one.
    pub max_attempts: u32,
    /// The delay before the second attempt. It doubles on each further
    /// attempt, up to `max_delay`.
    pub base_delay: Duration,
    /// The ceiling on the delay between attempts.
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    /// A policy for operations that are cheap and quick, such as reading the
    /// account quota.
    pub fn quick() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(5),
        }
    }

    /// A policy for operations that move data, such as uploading a chunk.
    /// These wait longer between attempts because the network has to recover
    /// before a large transfer will succeed.
    pub fn transfer() -> Self {
        Self {
            max_attempts: 5,
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(60),
        }
    }

    /// The delay before the attempt that follows `attempt` (1-based).
    fn delay_for(&self, attempt: u32) -> Duration {
        let factor = 1u32
            .checked_shl(attempt.saturating_sub(1))
            .unwrap_or(u32::MAX);
        let delay = self.base_delay.saturating_mul(factor);
        delay.min(self.max_delay)
    }
}

/// True when the failure is worth repeating.
///
/// A rate limit is repeated after the server's own hint has elapsed. A
/// network failure is repeated. An authentication failure, an integrity
/// failure, a missing object, and a quota error are not: they will not
/// improve on their own, and repeating them wastes the user's time and the
/// API's quota.
pub fn is_transient(error: &ProviderError) -> bool {
    matches!(
        error,
        ProviderError::Network(_) | ProviderError::RateLimited { .. }
    )
}

/// The delay to wait before the next attempt, honouring the provider's own
/// hint when the failure was a rate limit.
fn backoff(policy: &RetryPolicy, attempt: u32, error: &ProviderError) -> Duration {
    if let ProviderError::RateLimited { retry_after_secs } = error {
        // The server asked for a specific wait, so use it rather than the
        // exponential curve. It is still bounded twice: by a hard ceiling so
        // a hostile or mistaken value cannot stall a transfer for an hour,
        // and by the policy's own patience so a quick handshake does not sit
        // on the dialog for minutes. Capping can retry sooner than the server
        // asked; if the limit is still in force, the last attempt returns the
        // rate-limit error to the caller rather than waiting indefinitely.
        let requested = Duration::from_secs((*retry_after_secs).clamp(1, 300));
        return requested.min(policy.max_delay.max(policy.base_delay));
    }
    policy.delay_for(attempt)
}

/// Repeats `operation` while it fails for a transient reason.
///
/// The operation is attempted at least once. A failure that is not transient
/// is returned immediately, so an expired token or a checksum mismatch never
/// waits out a backoff.
pub async fn retry<F, Fut, T>(policy: &RetryPolicy, mut operation: F) -> Result<T, ProviderError>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<Output = Result<T, ProviderError>>,
{
    let mut attempt: u32 = 1;
    loop {
        match operation(attempt).await {
            Ok(value) => return Ok(value),
            Err(error) => {
                if !is_transient(&error) || attempt >= policy.max_attempts {
                    return Err(error);
                }

                let delay = backoff(policy, attempt, &error);
                tracing::warn!(
                    target: "virtualssd_provider_contract::resilience",
                    "Provider operation failed transiently (attempt {attempt}/{}): {error}. \
                     Retrying in {}s.",
                    policy.max_attempts,
                    delay.as_secs()
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_transient_failure_is_retried_until_it_succeeds() {
        let policy = RetryPolicy {
            max_attempts: 4,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        };
        let calls = Arc::new(AtomicU32::new(0));

        let result = retry(&policy, {
            let calls = calls.clone();
            move |attempt| {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    if attempt < 3 {
                        Err(ProviderError::Network("connection reset".into()))
                    } else {
                        Ok(attempt)
                    }
                }
            }
        })
        .await;

        assert_eq!(result.unwrap(), 3);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_permanent_failure_is_not_retried() {
        let policy = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        };
        let calls = Arc::new(AtomicU32::new(0));

        let result = retry(&policy, {
            let calls = calls.clone();
            move |_| {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err::<u32, _>(ProviderError::AuthExpired("token revoked".into()))
                }
            }
        })
        .await;

        assert!(result.is_err());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "an expired token must not be retried"
        );
    }

    #[tokio::test]
    async fn the_attempt_limit_is_respected() {
        let policy = RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        };
        let calls = Arc::new(AtomicU32::new(0));

        let result = retry(&policy, {
            let calls = calls.clone();
            move |_| {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err::<u32, _>(ProviderError::Network("offline".into()))
                }
            }
        })
        .await;

        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_backoff_grows_and_is_capped() {
        let policy = RetryPolicy {
            max_attempts: 10,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(10),
        };
        assert_eq!(policy.delay_for(1), Duration::from_secs(1));
        assert_eq!(policy.delay_for(2), Duration::from_secs(2));
        assert_eq!(policy.delay_for(3), Duration::from_secs(4));
        assert_eq!(policy.delay_for(10), Duration::from_secs(10));
    }

    #[test]
    fn a_rate_limit_uses_the_servers_own_hint() {
        let policy = RetryPolicy::default();
        let delay = backoff(
            &policy,
            1,
            &ProviderError::RateLimited {
                retry_after_secs: 17,
            },
        );
        assert_eq!(delay, Duration::from_secs(17));
    }

    #[test]
    fn an_absurd_rate_limit_hint_is_bounded() {
        let policy = RetryPolicy::default();
        let delay = backoff(
            &policy,
            1,
            &ProviderError::RateLimited {
                retry_after_secs: 86_400,
            },
        );
        assert!(
            delay <= Duration::from_secs(300),
            "a hostile retry hint must not stall the transfer, got {delay:?}"
        );
    }

    #[test]
    fn a_quick_policy_does_not_wait_out_a_long_rate_limit() {
        // A handshake should report the rate limit rather than leave the
        // Add Provider dialog waiting for minutes.
        let policy = RetryPolicy::quick();
        let delay = backoff(
            &policy,
            1,
            &ProviderError::RateLimited {
                retry_after_secs: 120,
            },
        );
        assert_eq!(delay, policy.max_delay);
    }
}
