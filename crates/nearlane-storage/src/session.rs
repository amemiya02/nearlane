//! One incoming transfer on disk: stage, verify, resume, commit, recover.
//!
//! Layout inside the receive folder while a transfer is running:
//!
//! ```text
//! .nearlane-staging-<key>/
//!   manifest     identity of the manifest the staged data belongs to
//!   progress     append-only log of (file, chunk, BLAKE3) for data already written
//!   payload/     the files, at their final relative paths
//!   commit.json  written once everything is complete and durable; from here on, only finish
//! ```
//!
//! The progress log is a hint, never trusted: resuming re-reads and re-hashes everything it lists.
//! That makes torn writes after a power loss harmless, so receiving needs no sync until commit.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use nearlane_proto::{
    ARENA_MAX_PAYLOAD, CHUNK_SIZE, MAX_REJECTED_ENTRIES, ManifestEntry, RejectedEntry, chunk_count, chunk_len,
    compute_hashlist_root, entry_kind, reject_reason,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::warn;

use crate::path_rules::{
    PathRuleError, STAGING_DIR_PREFIX, SessionPathRegistry, increment_conflict_name, validate_rel_path,
};
use crate::quarantine::{MetadataPolicy, apply_metadata};
use crate::safe_io::{
    StagingRoot, available_disk_space, preallocate, read_exact_at, rename_noreplace, sync_dir, sync_paths, write_all_at,
};

/// Free space left untouched on the destination volume.
pub const DEFAULT_SPACE_RESERVE_BYTES: u64 = 512 * 1024 * 1024;
/// Unfinished transfers are kept this long so the sender can resume them.
pub const STAGING_RETENTION: Duration = Duration::from_secs(72 * 3600);

/// Large files kept open between chunks. Bounds descriptors no matter how a peer orders chunks.
const MAX_OPEN_FILES: usize = 32;
const RECORD_LEN: usize = 40;
/// Chunk index marking a progress record as a whole small file.
const WHOLE_FILE: u32 = u32::MAX;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("not enough disk space: {missing_bytes} bytes short")]
    InsufficientSpace { missing_bytes: u64 },
    #[error("a file is larger than the destination volume allows")]
    FileTooLarge,
    #[error("sender exceeded what it announced: {0}")]
    QuotaExceeded(String),
    #[error("received data does not match the sender's: {0}")]
    IntegrityMismatch(String),
    #[error("{missing} item(s) never arrived")]
    Incomplete { missing: u64 },
    #[error(transparent)]
    Io(io::Error),
}

impl From<io::Error> for StorageError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::FileTooLarge => Self::FileTooLarge,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::InsufficientSpace { missing_bytes: 0 },
            _ => Self::Io(err),
        }
    }
}

type Result<T> = std::result::Result<T, StorageError>;

/// Totals the sender announced. Exceeding any of them ends the transfer.
#[derive(Debug, Clone, Copy)]
pub struct Announced {
    pub entries: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ReceiveOptions {
    pub dest_root: PathBuf,
    pub metadata: MetadataPolicy,
    pub space_reserve_bytes: u64,
}

/// What ended up in the receive folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitReport {
    pub committed_entries: u64,
    pub rejected_total: u64,
    pub rejected: Vec<RejectedEntry>,
    /// Final paths of the top-level items, after any ` (2)` renames.
    pub saved: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    Small,
    Large,
    /// Unsafe or colliding path. Its data is accepted and dropped so the rest can proceed.
    Rejected,
}

struct Entry {
    rel_path: String,
    size: u64,
    mtime_ns: i64,
    exec: bool,
    kind: Kind,
}

/// Read back after a crash. Versions up to 0.1.4 only wrote the names, and a folder, which is not
/// used: things go where the staging directory is.
#[derive(Default, Serialize, Deserialize)]
struct CommitPlan {
    top_level: Vec<String>,
    #[serde(default)]
    committed_entries: u64,
    #[serde(default)]
    rejected: Vec<RejectedEntry>,
    #[serde(default)]
    rejected_total: u64,
}

/// Collects the manifest. No file data can be accepted before [`finish`](Self::finish), which is
/// the only way to get a [`StagingSession`].
pub struct ManifestBuilder {
    dir: PathBuf,
    payload: StagingRoot,
    options: ReceiveOptions,
    announced: Announced,
    registry: SessionPathRegistry,
    entries: Vec<Entry>,
    bytes: u64,
    rejected: Vec<RejectedEntry>,
    rejected_total: u64,
    resume: bool,
}

pub enum Opened {
    Ready(ManifestBuilder),
    /// Everything had arrived before, but was not in its place yet. Now it is.
    Stored(CommitReport),
}

impl ManifestBuilder {
    /// Open the staging area for `key`, keeping earlier progress only if it was made against the
    /// same `manifest_id`.
    pub fn open(key: [u8; 16], manifest_id: [u8; 32], announced: Announced, options: ReceiveOptions) -> Result<Opened> {
        fs::create_dir_all(&options.dest_root)?;
        let dir = staging_dir(&options.dest_root, key);
        if let Some((_, report)) = finish_interrupted(&dir)?.filter(|(id, _)| *id == manifest_id) {
            return Ok(Opened::Stored(report));
        }
        let id_path = dir.join("manifest");
        let resume = fs::read(&id_path).is_ok_and(|id| id == manifest_id);
        if !resume {
            if dir.exists() {
                fs::remove_dir_all(&dir)?;
            }
            check_space(&options, announced.bytes)?;
        }
        let payload = StagingRoot::create(dir.join("payload"))?;
        if !resume {
            fs::write(id_path, manifest_id)?;
        }
        Ok(Opened::Ready(Self {
            dir,
            payload,
            options,
            announced,
            registry: SessionPathRegistry::default(),
            entries: Vec::new(),
            bytes: 0,
            rejected: Vec::new(),
            rejected_total: 0,
            resume,
        }))
    }

    pub fn add_page(&mut self, page: Vec<ManifestEntry>) -> Result<()> {
        for entry in page {
            if entry.index as usize != self.entries.len() {
                return Err(StorageError::QuotaExceeded("manifest entries are out of order".into()));
            }
            if self.entries.len() as u64 >= self.announced.entries {
                return Err(StorageError::QuotaExceeded("more entries than announced".into()));
            }
            self.bytes = self.bytes.saturating_add(entry.size);
            if self.bytes > self.announced.bytes {
                return Err(StorageError::QuotaExceeded("more bytes than announced".into()));
            }
            let kind = match entry.kind {
                entry_kind::DIRECTORY if entry.size == 0 => Some(Kind::Directory),
                entry_kind::SMALL_FILE if entry.size <= u64::from(ARENA_MAX_PAYLOAD) => Some(Kind::Small),
                entry_kind::LARGE_FILE if entry.size > 0 => Some(Kind::Large),
                _ => None,
            };
            let verdict = match (kind, self.registry.register(&entry.rel_path)) {
                (Some(kind), Ok(_)) => Ok(kind),
                (_, Err(PathRuleError::SessionCollision)) => Err(reject_reason::PATH_COLLISION),
                _ => Err(reject_reason::PATH_INVALID),
            };
            let kind = verdict.unwrap_or_else(|reason| {
                self.rejected_total += 1;
                if self.rejected.len() < MAX_REJECTED_ENTRIES {
                    self.rejected.push(RejectedEntry { index: entry.index, reason });
                }
                Kind::Rejected
            });
            if kind == Kind::Directory {
                self.payload.create_dir(&entry.rel_path)?;
            }
            self.entries.push(Entry {
                rel_path: entry.rel_path,
                size: entry.size,
                mtime_ns: entry.mtime_ns,
                exec: entry.exec,
                kind,
            });
        }
        Ok(())
    }

    /// Start accepting data. Re-verifies whatever an interrupted attempt left behind, which takes
    /// long for much data. If `stop` gets set meanwhile, only discarding the result makes sense.
    pub fn finish(self, stop: &AtomicBool) -> Result<StagingSession> {
        let missing = self.announced.entries - self.entries.len() as u64;
        if missing > 0 {
            return Err(StorageError::Incomplete { missing });
        }
        let log_path = self.dir.join("progress");
        let old_log = if self.resume { fs::read(&log_path).unwrap_or_default() } else { Vec::new() };
        let mut state = State {
            small_done: vec![false; self.entries.len()],
            large: HashMap::new(),
            open_files: VecDeque::new(),
            entries_done: 0,
            bytes_done: 0,
        };
        for entry in &self.entries {
            if matches!(entry.kind, Kind::Directory | Kind::Rejected) {
                state.entries_done += 1;
                state.bytes_done += entry.size;
            }
        }
        // Not in append mode, in which Windows refuses to cut the log.
        let log = OpenOptions::new().create(true).truncate(false).write(true).open(&log_path)?;
        let session = StagingSession {
            dir: self.dir,
            payload: self.payload,
            options: self.options,
            entries: self.entries,
            rejected: self.rejected,
            rejected_total: self.rejected_total,
            log: Mutex::new(log),
            state: Mutex::new(state),
        };
        session.restore(&old_log, stop)?;
        if self.resume && !stop.load(Ordering::Relaxed) {
            check_space(&session.options, session.unallocated_bytes())?;
        }
        Ok(session)
    }

    /// Delete everything received so far.
    pub fn discard(self) -> Result<()> {
        Ok(fs::remove_dir_all(&self.dir)?)
    }
}

fn check_space(options: &ReceiveOptions, bytes: u64) -> Result<()> {
    let needed = bytes.saturating_add(options.space_reserve_bytes);
    let available = available_disk_space(&options.dest_root)?;
    if available < needed {
        return Err(StorageError::InsufficientSpace { missing_bytes: needed - available });
    }
    Ok(())
}

struct LargeFile {
    hashes: Vec<Option<[u8; 32]>>,
    remaining: u32,
    sealed: bool,
}

struct State {
    small_done: Vec<bool>,
    large: HashMap<u32, LargeFile>,
    open_files: VecDeque<(u32, Arc<File>)>,
    /// Entries needing nothing more from the sender, except possibly a seal.
    entries_done: u64,
    bytes_done: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub entries_done: u64,
    pub bytes_done: u64,
}

/// A transfer being received. Writes may come from several threads at once.
pub struct StagingSession {
    dir: PathBuf,
    payload: StagingRoot,
    options: ReceiveOptions,
    entries: Vec<Entry>,
    rejected: Vec<RejectedEntry>,
    rejected_total: u64,
    log: Mutex<File>,
    state: Mutex<State>,
}

impl StagingSession {
    pub fn entry_count(&self) -> u32 {
        self.entries.len() as u32
    }

    pub fn progress(&self) -> Progress {
        let state = self.state.lock();
        Progress { entries_done: state.entries_done, bytes_done: state.bytes_done }
    }

    /// Whether the sender can skip small file `index`.
    pub fn has_small(&self, index: u32) -> bool {
        match self.entries.get(index as usize).map(|e| e.kind) {
            Some(Kind::Small) => self.state.lock().small_done[index as usize],
            Some(Kind::Rejected) => true,
            _ => false,
        }
    }

    /// Chunks of large files the sender can skip, as `(file index, per-chunk flags)`.
    pub fn completed_chunks(&self) -> Vec<(u32, Vec<bool>)> {
        let state = self.state.lock();
        let mut files: Vec<_> = state
            .large
            .iter()
            .map(|(index, file)| (*index, file.hashes.iter().map(Option::is_some).collect()))
            .collect();
        files.sort_unstable_by_key(|(index, _): &(u32, Vec<bool>)| *index);
        files
    }

    /// Store a batch of small files whose contents have already been verified.
    pub fn write_small(&self, files: &[(u32, &[u8])]) -> Result<()> {
        if files.len() > self.entries.len() {
            return Err(StorageError::QuotaExceeded("more files than announced".into()));
        }
        let mut records = Vec::with_capacity(files.len() * RECORD_LEN);
        let mut written = Vec::with_capacity(files.len());
        for &(index, data) in files {
            let entry = self.entry(index)?;
            if self.has_small(index) {
                continue;
            }
            if entry.kind != Kind::Small || data.len() as u64 != entry.size {
                return Err(StorageError::QuotaExceeded(format!("entry {index} is not what was announced")));
            }
            let file = self.payload.open_rw(&entry.rel_path, true)?;
            write_all_at(&file, 0, data)?;
            self.finish_file(entry, &file)?;
            push_record(&mut records, index, WHOLE_FILE, blake3::hash(data).as_bytes());
            written.push(index);
        }
        self.log.lock().write_all(&records)?;
        let mut state = self.state.lock();
        for index in written {
            self.mark_small(&mut state, index);
        }
        Ok(())
    }

    /// Store one chunk of a large file whose `hash` has already been verified.
    pub fn write_chunk(&self, index: u32, chunk: u32, hash: [u8; 32], data: &[u8]) -> Result<()> {
        let entry = self.entry(index)?;
        if entry.kind == Kind::Rejected {
            return Ok(());
        }
        if entry.kind != Kind::Large
            || chunk >= chunk_count(entry.size)
            || data.len() as u64 != chunk_len(entry.size, chunk)
        {
            return Err(StorageError::QuotaExceeded(format!(
                "chunk {chunk} of entry {index} is not what was announced"
            )));
        }
        let file = self.large_file(index, entry)?;
        write_all_at(&file, u64::from(chunk) * u64::from(CHUNK_SIZE), data)?;

        let mut record = Vec::with_capacity(RECORD_LEN);
        push_record(&mut record, index, chunk, &hash);
        self.log.lock().write_all(&record)?;
        if self.mark_chunk(&mut self.state.lock(), index, chunk, hash) {
            self.finish_file(entry, &file)?;
        }
        Ok(())
    }

    /// Check the sender's digest over all chunk hashes of a large file.
    ///
    /// Every chunk was verified on arrival, so a mismatch means the file changed at the sender
    /// between two attempts. What we hold is a mix of versions: it is discarded.
    pub fn seal(&self, index: u32, chunks: u32, root: [u8; 32]) -> Result<()> {
        if self.entry(index)?.kind != Kind::Large {
            return Ok(());
        }
        let mut state = self.state.lock();
        let hashes: Option<Vec<[u8; 32]>> =
            state.large.get(&index).and_then(|file| file.hashes.iter().copied().collect());
        match hashes {
            Some(hashes) if hashes.len() == chunks as usize && compute_hashlist_root(&hashes) == root => {
                state.large.get_mut(&index).expect("looked up above").sealed = true;
                Ok(())
            }
            _ => {
                self.forget_large(&mut state, index);
                drop(state);
                // Without the log, the next attempt starts over instead of repeating the mismatch.
                clear(&self.log.lock())?;
                Err(StorageError::IntegrityMismatch(format!("entry {index} failed its final check")))
            }
        }
    }

    /// Move everything into the receive folder. Fails, exposing nothing, unless every announced
    /// item is complete. On success the data survives power loss.
    pub fn commit(self) -> Result<CommitReport> {
        {
            let mut state = self.state.lock();
            state.open_files.clear();
            let unsealed = state.large.values().filter(|f| f.remaining == 0 && !f.sealed).count() as u64;
            let missing = self.entries.len() as u64 - state.entries_done + unsealed;
            if missing > 0 {
                return Err(StorageError::Incomplete { missing });
            }
        }
        let mut top_level = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut files = Vec::new();
        let mut dirs = BTreeSet::from([self.payload.path().to_path_buf()]);
        for entry in self.entries.iter().filter(|e| e.kind != Kind::Rejected) {
            let top = entry.rel_path.split('/').next().unwrap_or(&entry.rel_path);
            if seen.insert(top) {
                top_level.push(top.to_string());
            }
            let path = self.payload.path().join(&entry.rel_path);
            if entry.kind == Kind::Directory {
                dirs.insert(path);
            } else {
                dirs.extend(path.parent().map(Path::to_path_buf));
                files.push(path);
            }
        }
        if cfg!(unix) {
            files.extend(dirs);
        }
        sync_paths(&files)?;

        let plan = CommitPlan {
            top_level,
            committed_entries: self.entries.len() as u64 - self.rejected_total,
            rejected: self.rejected,
            rejected_total: self.rejected_total,
        };
        let plan_bytes = serde_json::to_vec(&plan).map_err(io::Error::from)?;
        let tmp = self.dir.join("commit.tmp");
        fs::write(&tmp, plan_bytes)?;
        sync_paths(std::slice::from_ref(&tmp))?;
        fs::rename(&tmp, self.dir.join("commit.json"))?;
        sync_dir(&self.dir)?;

        // Some Windows volumes keep the folder of an open file.
        drop(self.log);
        finish_commit(&self.dir, plan)
    }

    /// Bytes that still need room on the disk. Large files got theirs with the first chunk.
    fn unallocated_bytes(&self) -> u64 {
        let state = self.state.lock();
        let missing = self.entries.iter().zip(&state.small_done).filter(|(entry, done)| match entry.kind {
            Kind::Small => !**done,
            Kind::Large => {
                let path = self.payload.path().join(&entry.rel_path);
                !fs::symlink_metadata(path).is_ok_and(|meta| meta.len() == entry.size)
            }
            Kind::Directory | Kind::Rejected => false,
        });
        missing.map(|(entry, _)| entry.size).sum()
    }

    /// Delete everything received so far.
    pub fn discard(self) -> Result<()> {
        drop((self.state, self.log));
        Ok(fs::remove_dir_all(&self.dir)?)
    }

    fn entry(&self, index: u32) -> Result<&Entry> {
        self.entries
            .get(index as usize)
            .ok_or_else(|| StorageError::QuotaExceeded(format!("entry {index} was never announced")))
    }

    fn finish_file(&self, entry: &Entry, file: &File) -> Result<()> {
        let path = self.payload.path().join(&entry.rel_path);
        Ok(apply_metadata(file, &path, entry.mtime_ns, entry.exec, self.options.metadata)?)
    }

    fn large_file(&self, index: u32, entry: &Entry) -> Result<Arc<File>> {
        let mut state = self.state.lock();
        if let Some((_, file)) = state.open_files.iter().find(|(i, _)| *i == index) {
            return Ok(Arc::clone(file));
        }
        let file = self.payload.open_rw(&entry.rel_path, false)?;
        if file.metadata()?.len() != entry.size {
            preallocate(&file, entry.size)?;
        }
        let file = Arc::new(file);
        if state.open_files.len() == MAX_OPEN_FILES {
            state.open_files.pop_front();
        }
        state.open_files.push_back((index, Arc::clone(&file)));
        Ok(file)
    }

    fn mark_small(&self, state: &mut State, index: u32) {
        if !std::mem::replace(&mut state.small_done[index as usize], true) {
            state.entries_done += 1;
            state.bytes_done += self.entries[index as usize].size;
        }
    }

    /// Returns true when this chunk completes its file.
    fn mark_chunk(&self, state: &mut State, index: u32, chunk: u32, hash: [u8; 32]) -> bool {
        let size = self.entries[index as usize].size;
        let file = state.large.entry(index).or_insert_with(|| LargeFile {
            hashes: vec![None; chunk_count(size) as usize],
            remaining: chunk_count(size),
            sealed: false,
        });
        if file.hashes[chunk as usize].replace(hash).is_some() {
            return false;
        }
        file.remaining -= 1;
        let complete = file.remaining == 0;
        state.bytes_done += chunk_len(size, chunk);
        if complete {
            state.entries_done += 1;
            state.open_files.retain(|(i, _)| *i != index);
        }
        complete
    }

    /// Drop all progress on a large file, so that it counts as missing again.
    fn forget_large(&self, state: &mut State, index: u32) {
        let Some(file) = state.large.remove(&index) else { return };
        let size = self.entries[index as usize].size;
        let held = file.hashes.iter().zip(0..).filter(|(hash, _)| hash.is_some());
        state.bytes_done -= held.map(|(_, chunk)| chunk_len(size, chunk)).sum::<u64>();
        if file.remaining == 0 {
            state.entries_done -= 1;
        }
    }

    /// Re-hash everything `old_log` lists and keep what still matches.
    fn restore(&self, old_log: &[u8], stop: &AtomicBool) -> Result<()> {
        let records: Vec<_> = old_log.as_chunks().0.iter().map(parse_record).collect();
        let next = AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        std::thread::scope(|scope| {
            for _ in 0..workers.min(records.len()) {
                scope.spawn(|| {
                    while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        self.restore_record(*record);
                    }
                });
            }
        });
        if stop.load(Ordering::Relaxed) {
            return Ok(()); // The log still tells the next attempt what is there.
        }
        let state = self.state.lock();
        let mut log = Vec::with_capacity(records.len() * RECORD_LEN);
        for (index, chunk, hash) in records {
            let kept = match state.large.get(&index) {
                Some(file) => file.hashes.get(chunk as usize) == Some(&Some(hash)),
                None => chunk == WHOLE_FILE && state.small_done.get(index as usize) == Some(&true),
            };
            if kept {
                push_record(&mut log, index, chunk, &hash);
            }
        }
        // Only now, so that a crash while re-hashing does not lose the old log.
        let mut file = self.log.lock();
        clear(&file)?;
        Ok(file.write_all(&log)?)
    }

    fn restore_record(&self, (index, chunk, hash): (u32, u32, [u8; 32])) {
        let Some(entry) = self.entries.get(index as usize) else { return };
        let (offset, len) = match entry.kind {
            Kind::Small if chunk == WHOLE_FILE => (0, entry.size),
            Kind::Large if chunk < chunk_count(entry.size) => {
                (u64::from(chunk) * u64::from(CHUNK_SIZE), chunk_len(entry.size, chunk))
            }
            _ => return,
        };
        let Ok(file) = self.payload.open_existing(&entry.rel_path) else { return };
        let mut data = vec![0; len as usize];
        if !file.metadata().is_ok_and(|m| m.is_file() && m.len() == entry.size)
            || read_exact_at(&file, offset, &mut data).is_err()
            || *blake3::hash(&data).as_bytes() != hash
        {
            return;
        }
        let mut state = self.state.lock();
        if chunk == WHOLE_FILE {
            self.mark_small(&mut state, index);
        } else if self.mark_chunk(&mut state, index, chunk, hash) {
            drop(state);
            // The interrupted attempt may have stopped before applying metadata.
            if self.finish_file(entry, &file).is_err() {
                self.forget_large(&mut self.state.lock(), index);
            }
        }
    }
}

/// Empty the log. What is written next goes to its start.
fn clear(mut log: &File) -> io::Result<()> {
    log.set_len(0)?;
    log.rewind()
}

fn push_record(out: &mut Vec<u8>, index: u32, chunk: u32, hash: &[u8; 32]) {
    out.extend_from_slice(&index.to_le_bytes());
    out.extend_from_slice(&chunk.to_le_bytes());
    out.extend_from_slice(hash);
}

fn parse_record(raw: &[u8; RECORD_LEN]) -> (u32, u32, [u8; 32]) {
    let word = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().expect("fixed-size record"));
    (word(0), word(4), raw[8..].try_into().expect("fixed-size record"))
}

/// Rename staged items into place and remove the staging directory. Safe to repeat after a crash:
/// items already moved are no longer in `payload/`.
fn finish_commit(dir: &Path, plan: CommitPlan) -> Result<CommitReport> {
    let dest_root = dir.parent().expect("staging directories are inside the receive folder");
    let mut saved = Vec::with_capacity(plan.top_level.len());
    for name in &plan.top_level {
        // The plan was read from a disk that others may write to.
        if !validate_rel_path(name).is_ok_and(|segments| segments.len() == 1) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a damaged commit plan").into());
        }
        let src = dir.join("payload").join(name);
        let Ok(meta) = fs::symlink_metadata(&src) else { continue };
        let mut dst = dest_root.join(name);
        let mut attempt = 1;
        while let Err(err) = rename_noreplace(&src, &dst) {
            if err.kind() != io::ErrorKind::AlreadyExists || attempt == u32::MAX {
                return Err(err.into());
            }
            attempt += 1;
            dst = dest_root.join(increment_conflict_name(name, attempt, meta.is_dir()));
        }
        saved.push(dst);
    }
    sync_dir(dest_root)?;
    if let Err(err) = fs::remove_dir_all(dir) {
        // Harmless: everything has moved out, and the next startup tries again.
        warn!(dir = %dir.display(), %err, "could not remove staging directory");
    }
    let CommitPlan { committed_entries, rejected, rejected_total, .. } = plan;
    Ok(CommitReport { committed_entries, rejected_total, rejected, saved })
}

/// A transfer that had arrived completely when a crash or a full disk kept it from its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    pub key: [u8; 16],
    pub manifest_id: [u8; 32],
    pub report: CommitReport,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Now in the receive folder.
    pub finished: Vec<Recovered>,
    /// Partial transfers kept for the sender to resume.
    pub resumable: usize,
    /// Abandoned partial transfers that were deleted.
    pub expired: usize,
    pub failed: usize,
}

/// Finish or clean up what a crash left in `dest_root`. One bad directory never blocks the others.
pub fn recover_staging_dirs(dest_root: &Path) -> RecoveryReport {
    let mut report = RecoveryReport::default();
    for entry in fs::read_dir(dest_root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let key = name.to_str().and_then(|name| name.strip_prefix(STAGING_DIR_PREFIX));
        if let Some(key) = key.filter(|_| entry.file_type().is_ok_and(|t| t.is_dir()))
            && let Err(err) = recover_one(&entry.path(), key, &mut report)
        {
            warn!(dir = %entry.path().display(), %err, "could not recover staged transfer");
            report.failed += 1;
        }
    }
    report
}

fn recover_one(dir: &Path, hex_key: &str, report: &mut RecoveryReport) -> Result<()> {
    let mut key = [0; 16];
    if hex::decode_to_slice(hex_key, &mut key).is_ok()
        && let Some((manifest_id, done)) = finish_interrupted(dir)?
    {
        report.finished.push(Recovered { key, manifest_id, report: done });
        return Ok(());
    }
    let last_activity =
        fs::metadata(dir.join("progress")).or_else(|_| fs::metadata(dir)).and_then(|meta| meta.modified())?;
    if SystemTime::now().duration_since(last_activity).unwrap_or_default() <= STAGING_RETENTION {
        report.resumable += 1;
        return Ok(());
    }
    fs::remove_dir_all(dir)?;
    report.expired += 1;
    Ok(())
}

/// Delete what arrived of the transfer `key`, if anything did.
pub fn discard_staged(dest_root: &Path, key: [u8; 16]) -> Result<()> {
    match fs::remove_dir_all(staging_dir(dest_root, key)) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

fn staging_dir(dest_root: &Path, key: [u8; 16]) -> PathBuf {
    dest_root.join(format!("{STAGING_DIR_PREFIX}{}", hex::encode(key)))
}

/// Repeat the last step of a transfer that had arrived completely. Also tells its manifest.
fn finish_interrupted(dir: &Path) -> Result<Option<([u8; 32], CommitReport)>> {
    let plan = match fs::read(dir.join("commit.json")) {
        Ok(plan) => serde_json::from_slice(&plan).map_err(io::Error::from)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let manifest_id = fs::read(dir.join("manifest")).ok().and_then(|id| id.try_into().ok()).unwrap_or_default();
    Ok(Some((manifest_id, finish_commit(dir, plan)?)))
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
