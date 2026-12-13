//! Sender-Side Offline Queue (Reference-Only, 7-Day TTL, Staleness Verification) (§7.1).

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nearlane_identity::SpkiHash;
use serde::{Deserialize, Serialize};

/// Offline queue retention: 7 days (§7.1).
pub const OFFLINE_QUEUE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// Reference snapshot of a source file stored without copying its content (§7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileRef {
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueItemStatus {
    Pending,
    Delivering,
    FailedSourceChanged { path: String },
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineQueueItem {
    pub id: String,
    pub transfer_id: [u8; 16],
    pub target_spki_hash: SpkiHash,
    pub target_device_name: String,
    pub files: Vec<SourceFileRef>,
    pub created_at_ms: i64,
    pub status: QueueItemStatus,
}

impl SourceFileRef {
    pub fn snapshot(path: PathBuf) -> std::io::Result<Self> {
        let meta = fs::metadata(&path)?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        Ok(Self {
            path,
            size: if meta.is_dir() { 0 } else { meta.len() },
            mtime_ns,
            is_dir: meta.is_dir(),
        })
    }

    /// Check that the source file still exists and has unchanged `(size, mtime_ns)` (§7.1).
    pub fn verify_unchanged(&self) -> bool {
        let Ok(meta) = fs::metadata(&self.path) else {
            return false;
        };
        if meta.is_dir() != self.is_dir {
            return false;
        }
        if !self.is_dir && meta.len() != self.size {
            return false;
        }
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        mtime_ns == self.mtime_ns
    }
}

impl OfflineQueueItem {
    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) > OFFLINE_QUEUE_TTL.as_millis() as i64
    }

    /// Verify all referenced source paths are still intact before dispatching (§7.1).
    pub fn verify_sources(&self) -> Result<(), PathBuf> {
        for f in &self.files {
            if !f.verify_unchanged() {
                return Err(f.path.clone());
            }
        }
        Ok(())
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn detects_modified_or_deleted_queued_source() {
        let tmp = TempDir::new().unwrap();
        let p = tmp.path().join("draft.txt");
        fs::write(&p, b"v1").unwrap();
        let snap = SourceFileRef::snapshot(p.clone()).unwrap();
        assert!(snap.verify_unchanged());

        // Mutate file -> staleness check catches it!
        fs::write(&p, b"v2-longer").unwrap();
        assert!(!snap.verify_unchanged());

        // Delete file -> staleness check catches it!
        fs::remove_file(&p).unwrap();
        assert!(!snap.verify_unchanged());
    }
}
