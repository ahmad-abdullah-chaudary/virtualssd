//! Keeps the provider records in step with what the providers actually report.
//!
//! The user interface must never show a state the backend has not confirmed.
//! Every provider record therefore carries three things that are only ever
//! set from a real answer:
//!
//! - whether the provider answered at all,
//! - the account's storage quota, when the provider exposes one,
//! - which account the provider is connected as.
//!
//! When a provider reports no quota, that is recorded as `NotReported` rather
//! than as zero free space, because the two lead to different behaviour: the
//! first cannot be enforced, the second means the account is full.

use std::sync::Arc;

use virtualssd_provider_contract::{CloudStorageProvider, QuotaLimit, StorageQuota};

/// The result of asking a provider how it is doing.
pub struct ProviderHealth {
    /// True when the provider answered the request.
    pub connected: bool,
    /// Why the provider is not connected, when it is not.
    pub error_message: Option<String>,
    /// The account quota, when the provider reported one.
    pub quota: Option<StorageQuota>,
    /// The account the provider is connected as, when it can report one.
    pub account_identity: Option<String>,
}

/// How much of a limited account can still be promised to new disks.
///
/// A disk is created at its full capacity, but only the bytes that are
/// actually written are uploaded. Reserving the whole capacity therefore
/// keeps the promise that every disk on the account can eventually be filled,
/// which is what a user expects from a storage plan.
///
/// The account's used figure counts three things: this application's disks,
/// other files in the account, and the rest of the provider's services. Only
/// the first is already reserved by `committed_capacity`, so it is removed
/// from the used figure first; otherwise it would be counted twice and the
/// free space would be understated by everything the application has stored.
pub fn reservable_bytes(quota: &StorageQuota, committed_capacity: u64, remote_bytes: u64) -> u64 {
    let QuotaLimit::Limited(limit) = quota.limit else {
        // An unlimited account has nothing to reserve against, and an account
        // whose limit is unknown cannot be checked. Neither is zero free
        // space, and callers must not treat the zero as a full account.
        return 0;
    };

    let usage_outside_this_app = quota.used_bytes.saturating_sub(remote_bytes);
    limit
        .saturating_sub(usage_outside_this_app)
        .saturating_sub(committed_capacity)
}

/// Checks a provider and reports what it found.
///
/// The connection is checked first, and the quota is only read when the
/// provider answered. A provider that cannot be reached has no meaningful
/// quota, and reporting a stale one would be worse than reporting none.
pub async fn check<P>(provider: &Arc<P>) -> ProviderHealth
where
    P: CloudStorageProvider + ?Sized,
{
    match provider.verify_connection().await {
        Ok(()) => {
            // The quota is a separate request and may fail on its own - for
            // example when the granted scope cannot read it. That must not
            // turn a working provider into a broken one.
            let quota = match provider.get_quota().await {
                Ok(quota) => Some(quota),
                Err(e) => {
                    tracing::warn!(
                        target: "virtualssd_desktop::providers",
                        "Provider '{}' is connected but did not report a quota: {e}",
                        provider.provider_name()
                    );
                    None
                }
            };

            ProviderHealth {
                connected: true,
                error_message: None,
                quota,
                account_identity: provider.get_account_identity().await,
            }
        }
        Err(e) => {
            tracing::warn!(
                target: "virtualssd_desktop::providers",
                "Provider '{}' could not be reached: {e}",
                provider.provider_name()
            );
            ProviderHealth {
                connected: false,
                error_message: Some(e.to_string()),
                quota: None,
                account_identity: None,
            }
        }
    }
}

/// Formats a byte count for a message to the user.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn an_empty_limited_account_lends_its_whole_limit_to_the_first_disk() {
        let quota = StorageQuota::limited(15 * GB, 0);
        assert_eq!(reservable_bytes(&quota, 0, 0), 15 * GB);
    }

    #[test]
    fn files_outside_the_application_are_taken_off_the_top() {
        // 5 GB of photos, no VirtualSSD disks.
        let quota = StorageQuota::limited(15 * GB, 5 * GB);
        assert_eq!(reservable_bytes(&quota, 0, 0), 10 * GB);
    }

    #[test]
    fn the_capacity_of_existing_disks_is_reserved() {
        // 15 GB account, one 4 GB disk that has uploaded 1 GB. The remaining
        // 11 GB is what the account can promise a second disk.
        let quota = StorageQuota::limited(15 * GB, GB);
        assert_eq!(reservable_bytes(&quota, 4 * GB, GB), 11 * GB);
    }

    #[test]
    fn uploaded_bytes_are_not_counted_twice() {
        // The account reports 6 GB used: 1 GB by this application's disk and
        // 5 GB by other files. The disk's 4 GB capacity is reserved once.
        let quota = StorageQuota::limited(15 * GB, 6 * GB);
        assert_eq!(reservable_bytes(&quota, 4 * GB, GB), 6 * GB);
    }

    #[test]
    fn a_full_or_overfull_account_leaves_nothing_rather_than_wrapping() {
        let over = StorageQuota::limited(15 * GB, 20 * GB);
        assert_eq!(reservable_bytes(&over, 0, 0), 0);

        let fully_committed = StorageQuota::limited(15 * GB, 10 * GB);
        assert_eq!(reservable_bytes(&fully_committed, 15 * GB, 10 * GB), 0);
    }

    #[test]
    fn an_account_without_a_reported_limit_does_not_report_free_space_either() {
        // The zero here means "not enforceable", not "full". Callers check
        // the limit variant before enforcing anything.
        assert_eq!(reservable_bytes(&StorageQuota::unlimited(3 * GB), 0, 0), 0);
        assert_eq!(reservable_bytes(&StorageQuota::not_reported(), 0, 0), 0);
    }
}
