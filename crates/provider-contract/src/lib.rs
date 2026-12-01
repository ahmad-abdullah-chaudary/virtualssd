//! Provider Abstraction Contract for VirtualSSD.
//!
//! Standardizes remote cloud storage operations across Google Drive and Telegram.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use virtualssd_integrity::ChunkChecksum;
use virtualssd_manifest::DiskManifest;

pub mod resilience;
pub mod transport;

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("Authentication error or token expired: {0}")]
    AuthExpired(String),

    #[error("Cloud storage quota exceeded: {0}")]
    QuotaExceeded(String),

    #[error("Rate limited by provider: retry after {retry_after_secs} seconds")]
    RateLimited { retry_after_secs: u64 },

    #[error("Remote object not found: {0}")]
    NotFound(String),

    #[error("Integrity check failed on remote chunk: {0}")]
    IntegrityFailure(String),

    #[error("Network connection failure: {0}")]
    Network(String),

    #[error("Provider internal error: {0}")]
    Internal(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageQuota {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    /// What the provider was able to tell us about the account's limit.
    ///
    /// This matters because the three cases lead to different behaviour, and
    /// treating them the same would either invent a limit that does not exist
    /// or refuse a capacity that would fit:
    ///
    /// - `Limited` — the provider reported a concrete byte limit. The
    ///   application enforces it.
    /// - `Unlimited` — the provider stated that the account has no limit.
    ///   Nothing is enforced, because nothing needs to be.
    /// - `NotReported` — the provider does not expose a limit at all, or the
    ///   granted scope is too narrow to read one. The application cannot
    ///   enforce anything and says so rather than guessing.
    pub limit: QuotaLimit,
}

/// How much storage a provider account is allowed to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaLimit {
    /// The provider reported a hard limit in bytes.
    Limited(u64),
    /// The account has no limit.
    Unlimited,
    /// No limit could be determined.
    NotReported,
}

impl StorageQuota {
    /// Builds a quota with a known limit.
    pub fn limited(total_bytes: u64, used_bytes: u64) -> Self {
        Self {
            total_bytes,
            used_bytes,
            available_bytes: total_bytes.saturating_sub(used_bytes),
            limit: QuotaLimit::Limited(total_bytes),
        }
    }

    /// Builds a quota for an account with no limit.
    ///
    /// The used figure is still known, so it is reported; the available
    /// figure is unknown because there is nothing to subtract from.
    pub fn unlimited(used_bytes: u64) -> Self {
        Self {
            total_bytes: 0,
            used_bytes,
            available_bytes: 0,
            limit: QuotaLimit::Unlimited,
        }
    }

    /// Builds a quota for a provider that does not report one.
    pub fn not_reported() -> Self {
        Self {
            total_bytes: 0,
            used_bytes: 0,
            available_bytes: 0,
            limit: QuotaLimit::NotReported,
        }
    }

    /// True when a hard limit is known and can be enforced.
    pub fn has_enforceable_limit(&self) -> bool {
        matches!(self.limit, QuotaLimit::Limited(_))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadResult {
    pub remote_object_id: String,
    pub remote_version: u64,
    pub bytes_transferred: usize,
}

#[async_trait]
pub trait CloudStorageProvider: Send + Sync {
    /// Friendly name of provider (e.g., "Google Drive", "Telegram")
    fn provider_name(&self) -> &'static str;

    /// Verifies that provider credentials and network connection are healthy
    async fn verify_connection(&self) -> Result<(), ProviderError>;

    /// Fetches current cloud account storage quota
    async fn get_quota(&self) -> Result<StorageQuota, ProviderError>;

    /// Reports the account that the provider is connected as, when it can
    /// tell. This is what the user compares against the account they meant to
    /// authorise, so a provider that cannot report one says so.
    async fn get_account_identity(&self) -> Option<String> {
        None
    }

    /// Uploads a single chunk with cryptographic checksum verification
    async fn upload_chunk(
        &self,
        disk_id: Uuid,
        chunk_index: u64,
        data: &[u8],
        checksum: &ChunkChecksum,
    ) -> Result<UploadResult, ProviderError>;

    /// Downloads a single chunk from the cloud and verifies BLAKE3 hash
    async fn download_chunk(
        &self,
        disk_id: Uuid,
        chunk_index: u64,
        remote_object_id: &str,
        expected_checksum: &ChunkChecksum,
    ) -> Result<Vec<u8>, ProviderError>;

    /// Deletes a chunk object from the remote provider
    async fn delete_chunk(
        &self,
        disk_id: Uuid,
        chunk_index: u64,
        remote_object_id: &str,
    ) -> Result<(), ProviderError>;

    /// Removes an older remote object after a newer version of the same chunk
    /// was successfully uploaded. Providers that replace objects in place (for
    /// example Telegram message documents) can treat this as already handled.
    async fn delete_superseded_chunk(
        &self,
        disk_id: Uuid,
        chunk_index: u64,
        remote_object_id: &str,
    ) -> Result<(), ProviderError> {
        self.delete_chunk(disk_id, chunk_index, remote_object_id)
            .await
    }

    /// Publishes a new authoritative disk manifest
    async fn publish_manifest(&self, manifest: &DiskManifest) -> Result<(), ProviderError>;

    /// Retrieves the latest authoritative disk manifest from the cloud
    async fn fetch_manifest(&self, disk_id: Uuid) -> Result<DiskManifest, ProviderError>;

    /// Deletes the published manifest for a disk. Implementations must be
    /// idempotent: a manifest that is already absent is not an error.
    async fn delete_manifest(&self, disk_id: Uuid) -> Result<(), ProviderError>;

    /// Flushes any provider-side state that is written lazily during a
    /// transfer, so nothing is left behind when the transfer ends.
    ///
    /// The default implementation does nothing. Providers that keep durable
    /// per-transfer state override it to write that state out once.
    async fn flush_transfer_state(&self) -> Result<(), ProviderError> {
        Ok(())
    }

    /// Returns and clears the non-fatal problems reported by the last
    /// operation, such as a manifest index that could not be updated.
    ///
    /// These are warnings, not failures: the operation itself succeeded, but
    /// something the user should know about did not work. The default
    /// implementation reports nothing.
    fn take_operation_warnings(&self) -> Vec<String> {
        Vec::new()
    }
}
