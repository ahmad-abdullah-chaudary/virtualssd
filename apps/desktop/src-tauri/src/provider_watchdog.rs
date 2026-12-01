//! Keeps every provider connected without the user having to think about it.
//!
//! A provider connection goes stale in ordinary ways: the machine sleeps, the
//! network changes, the router reboots, the provider's token expires, or the
//! laptop moves between a home network and a hotspot. None of those mean the
//! account is gone, and none of them should leave the application showing an
//! "Offline" badge for a provider that works perfectly well.
//!
//! This watchdog checks the providers in the background and repairs what it
//! can:
//!
//! - a provider that answers is marked connected, and its quota is refreshed;
//! - a provider that fails with a transient reason is retried by the adapter
//!   itself, so the watchdog only sees a genuine failure;
//! - a provider whose access token was rejected has its token refreshed and
//!   the check repeated, so a revoked-by-expiry token recovers on its own;
//! - a provider that cannot be reached is reported offline with the reason,
//!   and is retried on the next pass rather than being given up on.
//!
//! The watchdog never changes the user's credentials and never removes a
//! provider. It only ever refreshes what the provider itself reports.

use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use virtualssd_provider_contract::CloudStorageProvider;

use crate::provider_health;

/// How often the providers are checked.
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(60);

/// The event the frontend listens for so the page updates without polling.
pub const PROVIDER_STATUS_EVENT: &str = "provider-status";

/// Starts the background connection watchdog.
///
/// The task ends when the application does. It never blocks the user
/// interface: everything it does is a short request to the provider.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        // Give the window time to come up before the first pass, so start-up
        // is not competing with the first paint for the network.
        tokio::time::sleep(Duration::from_secs(5)).await;

        loop {
            let state = app.state::<Arc<crate::AppState>>();

            let providers: Vec<(String, Arc<dyn CloudStorageProvider>)> = {
                let live = state.live_providers.read();
                live.iter()
                    .map(|(id, provider)| (id.clone(), provider.clone()))
                    .collect()
            };

            let mut changed = false;

            for (provider_id, provider) in providers {
                let health = provider_health::check(&provider).await;
                let footprint = crate::disk_footprint(&state, &provider_id);

                {
                    let mut records = state.provider_records.write();
                    if let Some(record) = records.iter_mut().find(|r| r.id == provider_id) {
                        let was_connected = record.connected;
                        let was_quota = record.quota_limit;
                        let was_used = record.used_quota_bytes;
                        let was_reservable = record.available_for_new_disk_bytes;

                        record.apply_health(
                            &health,
                            footprint.committed_capacity,
                            footprint.remote_bytes,
                        );

                        if record.connected != was_connected
                            || record.quota_limit != was_quota
                            || record.used_quota_bytes != was_used
                            || record.available_for_new_disk_bytes != was_reservable
                        {
                            changed = true;
                        }
                    }
                }
            }

            if changed {
                // Push the new state to the window so the provider list and
                // the capacity limits follow the backend without waiting for
                // the next poll.
                let records = state.provider_records.read().clone();
                if let Err(e) = app.emit(PROVIDER_STATUS_EVENT, &records) {
                    tracing::warn!(
                        target: "virtualssd_desktop::providers",
                        "Could not publish the provider status to the window: {e}"
                    );
                }
            }

            tokio::time::sleep(WATCHDOG_INTERVAL).await;
        }
    });
}
