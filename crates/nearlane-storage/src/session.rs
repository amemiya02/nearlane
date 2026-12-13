//! Session-Level Commit State Machine, Durable Journal, Resume Bitmaps, and Crash/Power-Loss Recovery (§6.1–6.3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nearlane_proto::{
    CHUNK_SIZE, ManifestEntry, RejectedEntry, SessionCommitAck, compute_hashlist_root, entry_kind,
    reject_reason,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{info, warn};

use crate::path_rules::{PathRuleError, SessionPathRegistry};
use crate::quarantine::{SecurityMetadataPolicy, apply_file_metadata_and_quarantine};
use crate::safe_io::{
    available_disk_space, batch_sync_staging, copy_dir_recursive, create_dir_beneath_root,
    fdatasync_file, increment_conflict_name, move_to_trash, open_file_beneath_root,
    preallocate_large_file, rename_noreplace, sync_file_path_data, sync_parent_dir,
    write_all_at_offset,
};

/// Space headroom reserved during preflight check: 512 MiB (§6.1 #1).
pub const DEFAULT_SPACE_RESERVE_BYTES: u64 = 512 * 1024 * 1024;
/// Staging directory retention before garbage collection: 72 hours (§6.1).
pub const STAGING_GC_AGE: Duration = Duration::from_secs(72 * 3600);
/// Checkpoint sync cadence: every 256 MiB or 5 seconds (§5.5).
pub const CHECKPOINT_BYTES_INTERVAL: u64 = 256 * 1024 * 1024;
pub const CHECKPOINT_TIME_INTERVAL: Duration = Duration::from_secs(5);
/// Staging directory prefix (never localized §10.6 #4).
pub const STAGING_DIR_PREFIX: &str = ".nearlane-staging-";
const JOURNAL_FILENAME: &str = ".nearlane-journal.json";

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("insufficient disk space: missing {missing_bytes} bytes")]
    InsufficientSpace { missing_bytes: u64 },
    #[error("file size {max_file_bytes} exceeds destination filesystem limit {limit}")]
    FileTooLarge { max_file_bytes: u64, limit: u64 },
    #[error("quota exceeded: {0}")]
    QuotaExceeded(String),
    #[error("integrity mismatch: {0}")]
    IntegrityMismatch(String),
    #[error("invalid state transition: {0}")]
    InvalidState(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("journal serialization error: {0}")]
    Journal(#[from] serde_json::Error),
}

/// Destination filesystem durability mode (§6.1 vs §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageTargetMode {
    /// Native filesystem supporting same-volume staging, atomic rename, and sync.
    NativeAtomic,
    /// Degraded mode (SAF, FAT32/exFAT, network share, Flatpak portal): stage privately,
    /// copy to `.<name>.nearlane-part`, then rename (§6.3).
    DegradedNonNative {
        /// Optional max single-file size (e.g. FAT32 = 4 GiB - 1).
        max_file_bytes: Option<u64>,
    },
}

/// Conflict resolution policy at commit time (§6.1 #5, §6.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictPolicy {
    /// Default: never overwrite; rename to `Name (2)`, `Name (3)`, ...
    AutoRename,
    /// Drop-folder overwrite mode (desktop opt-in per folder): move existing target to Trash first.
    OverwriteViaTrash,
}

/// Journal phase of a receive session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommitPhase {
    Staging,
    Synced,
    Committed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopLevelPlan {
    pub name: String,
    pub is_dir: bool,
    pub committed_as: Option<String>,
    /// If Drop-Folder Overwrite Mode moved a preexisting file to Trash, record path for recovery.
    pub trashed_previous: Option<String>,
}

/// Durable journal stored inside `.nearlane-staging-<transfer_id>/.nearlane-journal.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StagingJournal {
    pub transfer_id_hex: String,
    pub manifest_root_hex: String,
    pub dest_root: String,
    pub phase: CommitPhase,
    pub conflict_policy: ConflictPolicy,
    pub target_mode: StorageTargetMode,
    pub last_activity_unix_secs: u64,
    pub total_declared_bytes: u64,
    pub total_declared_entries: u64,
    /// Validated manifest entries keyed by `entry.index`.
    pub entries: BTreeMap<u32, ManifestEntry>,
    /// Entries rejected by §6.4 path rules.
    pub rejected: Vec<RejectedEntry>,
    pub rejected_total: u64,
    /// Small-file indices verified and flushed to disk.
    pub completed_small_files: BTreeSet<u32>,
    /// Per large-file verified & flushed chunks: `file_index -> { chunk_index -> blake3_hex }`.
    pub completed_chunks: BTreeMap<u32, BTreeMap<u32, String>>,
    /// Top-level items inside the staging payload directory to atomically rename on commit.
    pub top_level_plan: Vec<TopLevelPlan>,
}

/// Preflight check for disk space & filesystem single-file limit (§6.1 #1).
pub fn preflight_storage(
    dest_root: &Path,
    total_bytes: u64,
    max_file_bytes: u64,
    target_mode: StorageTargetMode,
    reserve_bytes: u64,
) -> Result<(), StorageError> {
    if let StorageTargetMode::DegradedNonNative {
        max_file_bytes: Some(limit),
    } = target_mode
    {
        if max_file_bytes > limit {
            return Err(StorageError::FileTooLarge {
                max_file_bytes,
                limit,
            });
        }
    }
    let avail = available_disk_space(dest_root)?;
    let needed = total_bytes.saturating_add(reserve_bytes);
    if avail < needed {
        return Err(StorageError::InsufficientSpace {
            missing_bytes: needed - avail,
        });
    }
    Ok(())
}

/// Staging directory path for a transfer session.
pub fn staging_dir_path(base_dir: &Path, transfer_id: &[u8; 16]) -> PathBuf {
    base_dir.join(format!("{STAGING_DIR_PREFIX}{}", hex::encode(transfer_id)))
}

fn payload_root(staging_dir: &Path) -> PathBuf {
    staging_dir.join("payload")
}

fn journal_path(staging_dir: &Path) -> PathBuf {
    staging_dir.join(JOURNAL_FILENAME)
}

/// Atomically persist the staging journal (`tmp` -> `fsync` -> `rename` -> `sync_dir`).
pub fn write_journal_atomic(staging_dir: &Path, journal: &StagingJournal) -> Result<(), StorageError> {
    let target = journal_path(staging_dir);
    let tmp = staging_dir.join(".nearlane-journal.tmp");
    let bytes = serde_json::to_vec_pretty(journal)?;
    {
        let mut f = File::create(&tmp)?;
        use std::io::Write;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &target)?;
    sync_parent_dir(staging_dir)?;
    Ok(())
}

pub fn read_journal(staging_dir: &Path) -> Result<StagingJournal, StorageError> {
    let bytes = fs::read(journal_path(staging_dir))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Live receiving session bound to a staging directory.
pub struct ReceiveStorageSession {
    pub transfer_id: [u8; 16],
    pub dest_root: PathBuf,
    pub staging_dir: PathBuf,
    pub security_policy: SecurityMetadataPolicy,
    pub journal: StagingJournal,
    path_registry: SessionPathRegistry,
    open_large_files: HashMap<u32, File>,
    written_file_paths: BTreeSet<PathBuf>,
    received_bytes_total: u64,
    bytes_since_checkpoint: u64,
    last_checkpoint_at: Instant,
    /// Pending un-checkpointed small files and chunks awaiting `fdatasync` before journal commit (§5.5).
    pending_small_files: Vec<u32>,
    pending_chunks: Vec<(u32, u32, [u8; 32])>,
    dirty_files: BTreeSet<PathBuf>,
    dirty_large_files: BTreeSet<u32>,
}

impl ReceiveStorageSession {
    /// Open or resume a staging session.
    pub fn open_or_resume(
        transfer_id: [u8; 16],
        manifest_root: [u8; 32],
        dest_root: PathBuf,
        private_staging_base: Option<PathBuf>,
        total_declared_entries: u64,
        total_declared_bytes: u64,
        max_file_bytes: u64,
        target_mode: StorageTargetMode,
        conflict_policy: ConflictPolicy,
        security_policy: SecurityMetadataPolicy,
        space_reserve_bytes: u64,
    ) -> Result<Self, StorageError> {
        fs::create_dir_all(&dest_root)?;
        let staging_parent = match target_mode {
            StorageTargetMode::NativeAtomic => dest_root.clone(),
            StorageTargetMode::DegradedNonNative { .. } => {
                private_staging_base.unwrap_or_else(|| dest_root.clone())
            }
        };
        fs::create_dir_all(&staging_parent)?;
        let staging_dir = staging_dir_path(&staging_parent, &transfer_id);

        // If staging dir + journal already exist, resume!
        if journal_path(&staging_dir).exists() {
            let mut journal = read_journal(&staging_dir)?;
            let mut path_registry = SessionPathRegistry::default();
            for entry in journal.entries.values() {
                let _ = path_registry.register(&entry.rel_path);
            }
            journal.last_activity_unix_secs = now_unix_secs();
            return Ok(Self {
                transfer_id,
                dest_root,
                staging_dir,
                security_policy,
                journal,
                path_registry,
                open_large_files: HashMap::new(),
                written_file_paths: BTreeSet::new(),
                received_bytes_total: 0,
                bytes_since_checkpoint: 0,
                last_checkpoint_at: Instant::now(),
                pending_small_files: Vec::new(),
                pending_chunks: Vec::new(),
                dirty_files: BTreeSet::new(),
                dirty_large_files: BTreeSet::new(),
            });
        }

        preflight_storage(
            &dest_root,
            total_declared_bytes,
            max_file_bytes,
            target_mode,
            space_reserve_bytes,
        )?;

        fs::create_dir_all(payload_root(&staging_dir))?;
        let journal = StagingJournal {
            transfer_id_hex: hex::encode(transfer_id),
            manifest_root_hex: hex::encode(manifest_root),
            dest_root: dest_root.to_string_lossy().into_owned(),
            phase: CommitPhase::Staging,
            conflict_policy,
            target_mode,
            last_activity_unix_secs: now_unix_secs(),
            total_declared_bytes,
            total_declared_entries,
            entries: BTreeMap::new(),
            rejected: Vec::new(),
            rejected_total: 0,
            completed_small_files: BTreeSet::new(),
            completed_chunks: BTreeMap::new(),
            top_level_plan: Vec::new(),
        };
        write_journal_atomic(&staging_dir, &journal)?;

        Ok(Self {
            transfer_id,
            dest_root,
            staging_dir,
            security_policy,
            journal,
            path_registry: SessionPathRegistry::default(),
            open_large_files: HashMap::new(),
            written_file_paths: BTreeSet::new(),
            received_bytes_total: 0,
            bytes_since_checkpoint: 0,
            last_checkpoint_at: Instant::now(),
            pending_small_files: Vec::new(),
            pending_chunks: Vec::new(),
            dirty_files: BTreeSet::new(),
            dirty_large_files: BTreeSet::new(),
        })
    }

    /// Ingest a page of `ManifestEntry` items, enforcing §5.4 runtime quotas and §6.4 path rules.
    ///
    /// If resuming and `manifest_root` changed, entries whose `(rel_path, size, mtime_ns)` changed
    /// have their progress reset (§5.5).
    pub fn ingest_manifest_entries(
        &mut self,
        entries: Vec<ManifestEntry>,
        new_manifest_root: [u8; 32],
    ) -> Result<(), StorageError> {
        let new_root_hex = hex::encode(new_manifest_root);
        let manifest_changed = self.journal.manifest_root_hex != new_root_hex;
        if manifest_changed {
            self.journal.manifest_root_hex = new_root_hex;
        }

        let payload_dir = payload_root(&self.staging_dir);

        for entry in entries {
            let total_seen = self.journal.entries.len() as u64 + self.journal.rejected_total;
            if total_seen >= self.journal.total_declared_entries
                && !self.journal.entries.contains_key(&entry.index)
            {
                return Err(StorageError::QuotaExceeded(
                    "manifest entries exceed SessionOffer.total_entries".into(),
                ));
            }

            // Re-check if already registered during resume
            if let Some(prev) = self.journal.entries.get(&entry.index).cloned() {
                if prev.rel_path == entry.rel_path
                    && prev.size == entry.size
                    && prev.mtime_ns == entry.mtime_ns
                {
                    continue; // Progress preserved (§5.5)
                }
                // Changed entry -> reset progress
                self.journal.completed_small_files.remove(&entry.index);
                self.journal.completed_chunks.remove(&entry.index);
            }

            match self.path_registry.register(&entry.rel_path) {
                Ok(segs) => {
                    let top_name = segs[0].to_string();
                    let top_is_dir = segs.len() > 1 || entry.kind == entry_kind::DIRECTORY;
                    if !self
                        .journal
                        .top_level_plan
                        .iter()
                        .any(|t| t.name == top_name)
                    {
                        self.journal.top_level_plan.push(TopLevelPlan {
                            name: top_name,
                            is_dir: top_is_dir,
                            committed_as: None,
                            trashed_previous: None,
                        });
                    }

                    if entry.kind == entry_kind::DIRECTORY {
                        create_dir_beneath_root(&payload_dir, &entry.rel_path)?;
                    }
                    self.journal.entries.insert(entry.index, entry);
                }
                Err(err) => {
                    let reason = match err {
                        PathRuleError::SessionCollision => reject_reason::PATH_COLLISION,
                        _ => reject_reason::PATH_INVALID,
                    };
                    self.journal.rejected_total += 1;
                    if self.journal.rejected.len() < nearlane_proto::MAX_REJECTED_ENTRIES {
                        self.journal.rejected.push(RejectedEntry {
                            index: entry.index,
                            reason,
                        });
                    }
                }
            }
        }

        // Enforce declared total bytes ceiling (§5.4)
        let manifest_bytes: u64 = self.journal.entries.values().map(|e| e.size).sum();
        if manifest_bytes > self.journal.total_declared_bytes {
            return Err(StorageError::QuotaExceeded(format!(
                "manifest declared bytes {manifest_bytes} exceeds SessionOffer {}",
                self.journal.total_declared_bytes
            )));
        }

        self.journal.last_activity_unix_secs = now_unix_secs();
        write_journal_atomic(&self.staging_dir, &self.journal)?;
        Ok(())
    }

    /// Write an Arena batch (already BLAKE3 verified in memory by transport/caller) into staging.
    pub fn write_verified_arena(
        &mut self,
        entries: &[(u32, &[u8])],
    ) -> Result<(), StorageError> {
        let payload_dir = payload_root(&self.staging_dir);
        for &(file_index, data) in entries {
            let Some(meta) = self.journal.entries.get(&file_index).cloned() else {
                continue; // Entry was rejected by path rules; skip writing cleanly
            };
            if meta.kind != entry_kind::SMALL_FILE {
                return Err(StorageError::QuotaExceeded(format!(
                    "entry {file_index} is not a small file"
                )));
            }
            if data.len() as u64 != meta.size {
                return Err(StorageError::QuotaExceeded(format!(
                    "small file {file_index} bytes {} != declared {}",
                    data.len(),
                    meta.size
                )));
            }
            self.received_bytes_total = self.received_bytes_total.saturating_add(data.len() as u64);
            if self.received_bytes_total > self.journal.total_declared_bytes {
                return Err(StorageError::QuotaExceeded(
                    "received bytes exceed SessionOffer.total_bytes".into(),
                ));
            }

            let file = open_file_beneath_root(&payload_dir, &meta.rel_path, true, true)?;
            write_all_at_offset(&file, 0, data)?;
            drop(file);
            let staged_path = payload_dir.join(&meta.rel_path);
            let file_name = Path::new(&meta.rel_path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            apply_file_metadata_and_quarantine(
                &staged_path,
                &file_name,
                meta.mtime_ns,
                meta.exec,
                self.security_policy,
            )?;
            self.written_file_paths.insert(staged_path.clone());
            self.dirty_files.insert(staged_path);
            self.pending_small_files.push(file_index);
            self.bytes_since_checkpoint += data.len() as u64;
        }
        self.maybe_checkpoint()?;
        Ok(())
    }

    /// Write a single verified large-file chunk at offset `chunk_index * CHUNK_SIZE` (§5.5, §6.2).
    pub fn write_verified_chunk(
        &mut self,
        file_index: u32,
        chunk_index: u32,
        chunk_hash: [u8; 32],
        data: &[u8],
    ) -> Result<(), StorageError> {
        let Some(meta) = self.journal.entries.get(&file_index).cloned() else {
            return Ok(()); // Rejected entry
        };
        if meta.kind != entry_kind::LARGE_FILE {
            return Err(StorageError::QuotaExceeded(format!(
                "entry {file_index} is not a large file"
            )));
        }
        let offset = (chunk_index as u64) * (CHUNK_SIZE as u64);
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| StorageError::QuotaExceeded("chunk offset overflow".into()))?;
        if end > meta.size {
            return Err(StorageError::QuotaExceeded(format!(
                "chunk end {end} exceeds declared file size {}",
                meta.size
            )));
        }

        // Deduplicate already-completed chunk (tail redundancy §5.6)
        if let Some(map) = self.journal.completed_chunks.get(&file_index) {
            if map.contains_key(&chunk_index) {
                return Ok(());
            }
        }
        if self
            .pending_chunks
            .iter()
            .any(|&(f, c, _)| f == file_index && c == chunk_index)
        {
            return Ok(());
        }

        let payload_dir = payload_root(&self.staging_dir);
        let staged_path = payload_dir.join(&meta.rel_path);
        if !self.open_large_files.contains_key(&file_index) {
            let file = open_file_beneath_root(&payload_dir, &meta.rel_path, true, false)?;
            preallocate_large_file(&file, meta.size)?;
            self.open_large_files.insert(file_index, file);
            self.written_file_paths.insert(staged_path.clone());
        }
        let file = self.open_large_files.get(&file_index).unwrap();
        write_all_at_offset(file, offset, data)?;

        self.dirty_large_files.insert(file_index);
        self.pending_chunks.push((file_index, chunk_index, chunk_hash));
        self.bytes_since_checkpoint += data.len() as u64;
        self.maybe_checkpoint()?;
        Ok(())
    }

    /// Verify a large file's `FileSeal` against our recorded chunk hashes (§5.5).
    ///
    /// Returns `Ok(true)` if the hashlist root matches; `Ok(false)` if mismatched so the caller
    /// can request the `FileHashList` stream and pinpoint bad chunks.
    pub fn verify_file_seal(
        &mut self,
        file_index: u32,
        expected_chunk_count: u32,
        expected_root: [u8; 32],
    ) -> Result<bool, StorageError> {
        self.flush_checkpoint()?;
        let Some(meta) = self.journal.entries.get(&file_index).cloned() else {
            return Ok(true); // Rejected entry
        };
        let Some(chunks) = self.journal.completed_chunks.get(&file_index) else {
            return Ok(expected_chunk_count == 0);
        };
        if chunks.len() != expected_chunk_count as usize {
            return Ok(false);
        }
        let mut ordered = Vec::with_capacity(expected_chunk_count as usize);
        for idx in 0..expected_chunk_count {
            let Some(hex_h) = chunks.get(&idx) else {
                return Ok(false);
            };
            let bytes = hex::decode(hex_h).map_err(|e| StorageError::IntegrityMismatch(e.to_string()))?;
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            ordered.push(arr);
        }
        let computed = compute_hashlist_root(&ordered);
        if computed != expected_root {
            return Ok(false);
        }

        // Seal verified -> close handle and apply metadata + quarantine
        self.open_large_files.remove(&file_index);
        let staged_path = payload_root(&self.staging_dir).join(&meta.rel_path);
        let file_name = Path::new(&meta.rel_path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        apply_file_metadata_and_quarantine(
            &staged_path,
            &file_name,
            meta.mtime_ns,
            meta.exec,
            self.security_policy,
        )?;
        Ok(true)
    }

    /// Compare a sender-supplied `FileHashList` chunk slice against our local hashes and return
    /// indices of mismatched or missing chunks (§5.5).
    pub fn diff_file_hashes(
        &self,
        file_index: u32,
        start_chunk: u32,
        sender_hashes: &[[u8; 32]],
    ) -> Vec<u32> {
        let local = self.journal.completed_chunks.get(&file_index);
        let mut bad = Vec::new();
        for (i, expected) in sender_hashes.iter().enumerate() {
            let chunk_idx = start_chunk + i as u32;
            let expected_hex = hex::encode(expected);
            let matches = local
                .and_then(|m| m.get(&chunk_idx))
                .map(|h| h == &expected_hex)
                .unwrap_or(false);
            if !matches {
                bad.push(chunk_idx);
            }
        }
        bad
    }

    /// Enforce checkpoint ordering (§5.5): `fdatasync` data files FIRST, THEN persist journal!
    fn maybe_checkpoint(&mut self) -> Result<(), StorageError> {
        if self.bytes_since_checkpoint >= CHECKPOINT_BYTES_INTERVAL
            || self.last_checkpoint_at.elapsed() >= CHECKPOINT_TIME_INTERVAL
        {
            self.flush_checkpoint()?;
        }
        Ok(())
    }

    pub fn flush_checkpoint(&mut self) -> Result<(), StorageError> {
        if self.pending_small_files.is_empty() && self.pending_chunks.is_empty() {
            return Ok(());
        }
        // Step 1: fdatasync all modified files BEFORE updating the journal (§5.5)
        for &fidx in &self.dirty_large_files {
            if let Some(file) = self.open_large_files.get(&fidx) {
                fdatasync_file(file)?;
            } else if let Some(meta) = self.journal.entries.get(&fidx) {
                let staged_path = payload_root(&self.staging_dir).join(&meta.rel_path);
                if staged_path.exists() {
                    sync_file_path_data(&staged_path)?;
                }
            }
        }
        self.dirty_large_files.clear();

        for p in &self.dirty_files {
            if p.exists() {
                sync_file_path_data(p)?;
            }
        }
        self.dirty_files.clear();

        // Step 2: Record completed items in journal and atomically persist journal
        for idx in self.pending_small_files.drain(..) {
            self.journal.completed_small_files.insert(idx);
        }
        for (fidx, cidx, hash) in self.pending_chunks.drain(..) {
            self.journal
                .completed_chunks
                .entry(fidx)
                .or_default()
                .insert(cidx, hex::encode(hash));
        }
        self.journal.last_activity_unix_secs = now_unix_secs();
        write_journal_atomic(&self.staging_dir, &self.journal)?;
        self.bytes_since_checkpoint = 0;
        self.last_checkpoint_at = Instant::now();
        Ok(())
    }

    /// Execute session-level sync + atomic top-level commit (§6.1 #4–#6) and return `SessionCommitAck`.
    pub fn commit(mut self) -> Result<SessionCommitAck, StorageError> {
        self.flush_checkpoint()?;
        self.open_large_files.clear();

        let all_files: Vec<PathBuf> = self.written_file_paths.iter().cloned().collect();
        // Step 4: Batch sync to storage media -> mark SYNCED
        batch_sync_staging(&self.staging_dir, &all_files)?;
        self.journal.phase = CommitPhase::Synced;
        self.journal.last_activity_unix_secs = now_unix_secs();
        write_journal_atomic(&self.staging_dir, &self.journal)?;

        // Step 5 & 6: Atomic top-level rename (or degraded copy+rename) -> COMMITTED -> cleanup
        finalize_synced_session(&self.staging_dir, &mut self.journal)?;

        let committed_entries = self.journal.entries.len() as u64;
        let ack = SessionCommitAck {
            transfer_id: self.transfer_id,
            committed_entries,
            rejected_total: self.journal.rejected_total,
            rejected: self.journal.rejected.clone(),
        };
        let _ = fs::remove_dir_all(&self.staging_dir);
        Ok(ack)
    }

    /// Delete staging immediately on user cancellation (§5.4).
    pub fn discard_on_user_cancel(mut self) -> Result<(), StorageError> {
        self.open_large_files.clear();
        if self.staging_dir.exists() {
            fs::remove_dir_all(&self.staging_dir)?;
        }
        Ok(())
    }
}

/// Complete top-level moves for a session whose journal is already `CommitPhase::Synced`.
/// Shared by normal commit AND crash/power-loss recovery (§6.1)!
pub fn finalize_synced_session(
    staging_dir: &Path,
    journal: &mut StagingJournal,
) -> Result<(), StorageError> {
    if journal.phase == CommitPhase::Committed {
        return Ok(());
    }
    if journal.phase != CommitPhase::Synced {
        return Err(StorageError::InvalidState(
            "cannot finalize session before SYNCED phase".into(),
        ));
    }

    let dest_root = PathBuf::from(&journal.dest_root);
    fs::create_dir_all(&dest_root)?;
    let payload_dir = payload_root(staging_dir);

    for idx in 0..journal.top_level_plan.len() {
        if journal.top_level_plan[idx].committed_as.is_some() {
            continue;
        }
        let name = journal.top_level_plan[idx].name.clone();
        let is_dir = journal.top_level_plan[idx].is_dir;
        let src = payload_dir.join(&name);
        if !src.exists() {
            // Already moved before a power loss right before journal write
            journal.top_level_plan[idx].committed_as = Some(name);
            continue;
        }

        let final_name = match journal.target_mode {
            StorageTargetMode::NativeAtomic => {
                commit_top_level_native(&src, &dest_root, &name, is_dir, journal, idx)?
            }
            StorageTargetMode::DegradedNonNative { .. } => {
                commit_top_level_degraded(&src, &dest_root, &name, is_dir)?
            }
        };

        journal.top_level_plan[idx].committed_as = Some(final_name);
        write_journal_atomic(staging_dir, journal)?;
    }

    sync_parent_dir(&dest_root)?;
    journal.phase = CommitPhase::Committed;
    journal.last_activity_unix_secs = now_unix_secs();
    write_journal_atomic(staging_dir, journal)?;
    Ok(())
}

fn commit_top_level_native(
    src: &Path,
    dest_root: &Path,
    name: &str,
    is_dir: bool,
    journal: &mut StagingJournal,
    plan_idx: usize,
) -> Result<String, StorageError> {
    let dst = dest_root.join(name);
    match rename_noreplace(src, &dst) {
        Ok(()) => return Ok(name.to_string()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(StorageError::Io(e)),
    }

    match journal.conflict_policy {
        ConflictPolicy::OverwriteViaTrash => {
            // Two-step logged trash overwrite (§6.1 #5, §6.7)
            if journal.top_level_plan[plan_idx].trashed_previous.is_none() && dst.exists() {
                let trashed = move_to_trash(&dst)?;
                journal.top_level_plan[plan_idx].trashed_previous =
                    Some(trashed.to_string_lossy().into_owned());
            }
            rename_noreplace(src, &dst)?;
            Ok(name.to_string())
        }
        ConflictPolicy::AutoRename => {
            for attempt in 2..100_000u32 {
                let candidate = increment_conflict_name(name, attempt, is_dir);
                let cand_dst = dest_root.join(&candidate);
                match rename_noreplace(src, &cand_dst) {
                    Ok(()) => return Ok(candidate),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(StorageError::Io(e)),
                }
            }
            Err(StorageError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "exhausted conflict rename attempts",
            )))
        }
    }
}

/// Degraded commit for SAF / FAT32 / exFAT / network shares (§6.3):
/// write to `.<name>.nearlane-part`, then rename to final name.
fn commit_top_level_degraded(
    src: &Path,
    dest_root: &Path,
    name: &str,
    is_dir: bool,
) -> Result<String, StorageError> {
    let part = dest_root.join(format!(".{name}.nearlane-part"));
    if is_dir {
        copy_dir_recursive(src, &part)?;
    } else {
        fs::copy(src, &part)?;
    }
    let mut final_name = name.to_string();
    let mut attempt = 1u32;
    loop {
        let dst = dest_root.join(&final_name);
        if !dst.exists() {
            fs::rename(&part, &dst)?;
            return Ok(final_name);
        }
        attempt += 1;
        final_name = increment_conflict_name(name, attempt, is_dir);
    }
}

/// Startup recovery report across all staging directories found under `root_dir` (§6.1 Recovery).
#[derive(Debug, Default)]
pub struct RecoveryReport {
    pub completed_synced_sessions: Vec<String>,
    pub preserved_resumable_sessions: Vec<String>,
    pub garbage_collected_sessions: Vec<String>,
}

/// Scan `root_dir` on daemon/app startup and recover any `.nearlane-staging-*` directories (§6.1):
/// - `SYNCED`: complete remaining top-level renames and clean up staging dir.
/// - `COMMITTED`: clean up leftover staging dir.
/// - `STAGING`: preserve for resume unless inactive > 72 hours (then GC).
pub fn recover_staging_dirs(root_dir: &Path) -> Result<RecoveryReport, StorageError> {
    let mut report = RecoveryReport::default();
    if !root_dir.exists() {
        return Ok(report);
    }
    let now = now_unix_secs();

    for entry in fs::read_dir(root_dir)? {
        let entry = entry?;
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if !name.starts_with(STAGING_DIR_PREFIX) || !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        match read_journal(&dir) {
            Ok(mut journal) => match journal.phase {
                CommitPhase::Committed => {
                    let _ = fs::remove_dir_all(&dir);
                    report.completed_synced_sessions.push(journal.transfer_id_hex);
                }
                CommitPhase::Synced => {
                    info!(transfer = %journal.transfer_id_hex, "recovering SYNCED session to COMMITTED");
                    finalize_synced_session(&dir, &mut journal)?;
                    let _ = fs::remove_dir_all(&dir);
                    report.completed_synced_sessions.push(journal.transfer_id_hex);
                }
                CommitPhase::Staging => {
                    let age_secs = now.saturating_sub(journal.last_activity_unix_secs);
                    if age_secs > STAGING_GC_AGE.as_secs() {
                        let _ = fs::remove_dir_all(&dir);
                        report.garbage_collected_sessions.push(journal.transfer_id_hex);
                    } else {
                        report.preserved_resumable_sessions.push(journal.transfer_id_hex);
                    }
                }
            },
            Err(e) => {
                warn!(dir = %dir.display(), error = %e, "corrupt or incomplete staging journal; removing");
                let _ = fs::remove_dir_all(&dir);
                report.garbage_collected_sessions.push(name.into_owned());
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn atomic_commit_auto_rename_and_quarantine() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        fs::create_dir_all(&dest).unwrap();
        // Pre-existing file triggers Name (2) rename
        fs::write(dest.join("hello.txt"), b"existing").unwrap();

        let tid = [0x11u8; 16];
        let mut sess = ReceiveStorageSession::open_or_resume(
            tid,
            [0x22u8; 32],
            dest.clone(),
            None,
            3,
            100,
            100,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::guest(),
            0,
        )
        .unwrap();

        sess.ingest_manifest_entries(
            vec![
                ManifestEntry {
                    index: 0,
                    kind: entry_kind::SMALL_FILE,
                    rel_path: "hello.txt".into(),
                    size: 5,
                    mtime_ns: 1_700_000_000_000_000_000,
                    exec: true, // Guest must NOT keep exec bit!
                },
                ManifestEntry {
                    index: 1,
                    kind: entry_kind::SMALL_FILE,
                    rel_path: "../evil.sh".into(), // Must be rejected!
                    size: 4,
                    mtime_ns: 0,
                    exec: true,
                },
                ManifestEntry {
                    index: 2,
                    kind: entry_kind::DIRECTORY,
                    rel_path: "empty_dir".into(),
                    size: 0,
                    mtime_ns: 0,
                    exec: false,
                },
            ],
            [0x22u8; 32],
        )
        .unwrap();

        sess.write_verified_arena(&[(0, b"world")]).unwrap();
        let ack = sess.commit().unwrap();
        assert_eq!(ack.committed_entries, 2);
        assert_eq!(ack.rejected_total, 1);
        assert_eq!(ack.rejected[0].reason, reject_reason::PATH_INVALID);

        // Original untouched; new file renamed to `hello (2).txt`
        assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), b"existing");
        assert_eq!(fs::read(dest.join("hello (2).txt")).unwrap(), b"world");
        assert!(dest.join("empty_dir").is_dir());

        #[cfg(target_os = "macos")]
        assert!(crate::quarantine::has_macos_quarantine(&dest.join("hello (2).txt")));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dest.join("hello (2).txt")).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0, "Guest must never preserve executable bits");
        }
    }

    #[test]
    fn recovery_completes_synced_session_after_simulated_crash() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        fs::create_dir_all(&dest).unwrap();

        let tid = [0x33u8; 16];
        let mut sess = ReceiveStorageSession::open_or_resume(
            tid,
            [0x44u8; 32],
            dest.clone(),
            None,
            1,
            11,
            11,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::fleet_default(),
            0,
        )
        .unwrap();
        sess.ingest_manifest_entries(
            vec![ManifestEntry {
                index: 0,
                kind: entry_kind::SMALL_FILE,
                rel_path: "docs/report.txt".into(),
                size: 11,
                mtime_ns: 0,
                exec: false,
            }],
            [0x44u8; 32],
        )
        .unwrap();
        sess.write_verified_arena(&[(0, b"crash-proof")]).unwrap();
        sess.flush_checkpoint().unwrap();

        // Simulate power loss RIGHT AFTER marking SYNCED but BEFORE top-level rename
        sess.journal.phase = CommitPhase::Synced;
        write_journal_atomic(&sess.staging_dir, &sess.journal).unwrap();
        drop(sess);

        assert!(!dest.join("docs/report.txt").exists());
        let report = recover_staging_dirs(&dest).unwrap();
        assert_eq!(report.completed_synced_sessions.len(), 1);
        assert_eq!(fs::read(dest.join("docs/report.txt")).unwrap(), b"crash-proof");
    }

    #[test]
    fn large_file_chunk_checkpoint_seal_and_commit() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        fs::create_dir_all(&dest).unwrap();

        let chunk0 = vec![0xABu8; CHUNK_SIZE as usize];
        let chunk1 = vec![0xCDu8; 512 * 1024];
        let total_size = (chunk0.len() + chunk1.len()) as u64;
        let h0 = *blake3::hash(&chunk0).as_bytes();
        let h1 = *blake3::hash(&chunk1).as_bytes();
        let root = compute_hashlist_root(&[h0, h1]);

        let tid = [0x77u8; 16];
        let mut sess = ReceiveStorageSession::open_or_resume(
            tid,
            [0x88u8; 32],
            dest.clone(),
            None,
            1,
            total_size,
            total_size,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::guest(),
            0,
        )
        .unwrap();
        sess.ingest_manifest_entries(
            vec![ManifestEntry {
                index: 0,
                kind: entry_kind::LARGE_FILE,
                rel_path: "archive.zip".into(),
                size: total_size,
                mtime_ns: 1_700_000_000_000_000_000,
                exec: false,
            }],
            [0x88u8; 32],
        )
        .unwrap();

        // Write chunk 0 and flush mid-transfer checkpoint (exercises Windows FlushFileBuffers!)
        sess.write_verified_chunk(0, 0, h0, &chunk0).unwrap();
        sess.flush_checkpoint().unwrap();

        // Write chunk 1, verify FileSeal, and commit
        sess.write_verified_chunk(0, 1, h1, &chunk1).unwrap();
        assert!(sess.verify_file_seal(0, 2, root).unwrap());
        let ack = sess.commit().unwrap();
        assert_eq!(ack.committed_entries, 1);

        let committed = fs::read(dest.join("archive.zip")).unwrap();
        assert_eq!(committed.len(), total_size as usize);
        assert_eq!(&committed[..chunk0.len()], &chunk0[..]);
        assert_eq!(&committed[chunk0.len()..], &chunk1[..]);
    }
}
