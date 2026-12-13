//! End-to-End Streaming Transfer Protocol Engine (Sender & Receiver) over `MultiPathLink` (§5.4–5.6).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nearlane_proto::{
    ARENA_FILE_THRESHOLD, ARENA_MAX_PAYLOAD, ArenaAck, ArenaEntry, ArenaHeader, CHUNK_SIZE,
    Cancel, ChunkAck, ChunkHeader, ErrorFrame, FileHashListPage, FileSeal, HashListRequest,
    MAX_BULK_FRAME_BYTES, MAX_CONTROL_FRAME_BYTES, MAX_HASHLIST_PAGE_ITEMS,
    MAX_MANIFEST_PAGE_ENTRIES, MAX_TOP_LEVEL_NAMES, ManifestEntry, ManifestPage, Preview,
    ResumeStatePage, SessionCommit, SessionCommitAck, SessionOffer, SessionVerdict, WireFrame,
    compute_hashlist_root, compute_manifest_root, entry_kind, error_code, frame_type, preview_kind,
    stream_tag, transfer_kind, verdict_code, write_envelope_async,
};
use nearlane_storage::{
    ConflictPolicy, ReceiveStorageSession, SecurityMetadataPolicy, StorageTargetMode,
};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::TransportError;
use crate::link::MultiPathLink;
use crate::scheduler::{ChunkKey, ChunkScheduler};

/// Timeout waiting for control handshake / manifest / resume frames.
pub const CONTROL_IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout waiting for receiver `SessionVerdict` (exceeds 60s Guest approval TTL).
pub const VERDICT_TIMEOUT: Duration = Duration::from_secs(75);
/// Maximum inactivity window during active transfer before reporting a stall/disconnect.
pub const TRANSFER_STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout waiting for final `SessionCommitAck` (allows multi-GB fsync on slower disks).
pub const COMMIT_ACK_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_UNIT_RETRIES: u32 = 5;

/// Lifecycle phase reported alongside live transfer progress events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferPhase {
    WaitingApproval,
    Transferring,
    Committing,
}

impl TransferPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WaitingApproval => "waiting_approval",
            Self::Transferring => "transferring",
            Self::Committing => "committing",
        }
    }
}

async fn with_timeout<T, F>(dur: Duration, label: &str, fut: F) -> Result<T, TransportError>
where
    F: std::future::Future<Output = Result<T, TransportError>>,
{
    match tokio::time::timeout(dur, fut).await {
        Ok(res) => res,
        Err(_) => Err(TransportError::Timeout(format!(
            "{label} ({}s)",
            dur.as_secs()
        ))),
    }
}

struct AbortOnDrop(Vec<tokio::task::JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        for handle in &self.0 {
            handle.abort();
        }
    }
}

/// Local item prepared for sending.
#[derive(Debug, Clone)]
pub struct LocalSendItem {
    pub entry: ManifestEntry,
    pub source_path: Option<PathBuf>,
    /// In-memory content (used for `transfer_kind::TEXT` / `CLIPBOARD`).
    pub inline_bytes: Option<Vec<u8>>,
}

/// Prepared outbound transfer bundle (manifest + local source mapping + skipped count).
#[derive(Debug, Clone)]
pub struct PreparedTransfer {
    pub transfer_id: [u8; 16],
    pub kind: u16,
    pub manifest_root: [u8; 32],
    pub items: Vec<LocalSendItem>,
    pub total_bytes: u64,
    pub max_file_bytes: u64,
    pub top_level_names: Vec<String>,
    pub skipped_symlinks_or_special: u64,
    pub preview: Option<Preview>,
}

/// Live transfer progress event (aggregated to 10 Hz by IPC layer §4.4).
#[derive(Debug, Clone)]
pub struct TransferProgressEvent {
    pub transfer_id: [u8; 16],
    pub phase: TransferPhase,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub entries_completed: u64,
    pub total_entries: u64,
    pub speed_bytes_per_sec: u64,
}

/// Walk local files/directories to build a `PreparedTransfer` adhering to §6.5 metadata semantics:
/// - Preserves empty directories
/// - Skips symlinks by default (counting them in `skipped_symlinks_or_special`), or follows if `follow_symlinks = true`
/// - Skips FIFOs, sockets, device files
pub fn prepare_files_for_send(
    transfer_id: [u8; 16],
    paths: &[PathBuf],
    follow_symlinks: bool,
    preview: Option<Preview>,
) -> Result<PreparedTransfer, TransportError> {
    let mut items = Vec::new();
    let mut top_level_names = Vec::new();
    let mut skipped: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut max_file_bytes: u64 = 0;

    fn visit(
        path: &Path,
        rel_prefix: &str,
        follow_symlinks: bool,
        items: &mut Vec<LocalSendItem>,
        skipped: &mut u64,
        total_bytes: &mut u64,
        max_file_bytes: &mut u64,
    ) -> Result<(), TransportError> {
        let meta = if follow_symlinks {
            fs::metadata(path)?
        } else {
            fs::symlink_metadata(path)?
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            *skipped += 1;
            return Ok(());
        }
        if !ft.is_file() && !ft.is_dir() {
            // Skip sockets, FIFOs, block/char devices (§6.5)
            *skipped += 1;
            return Ok(());
        }

        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);

        if ft.is_dir() {
            let idx = items.len() as u32;
            items.push(LocalSendItem {
                entry: ManifestEntry {
                    index: idx,
                    kind: entry_kind::DIRECTORY,
                    rel_path: rel_prefix.to_string(),
                    size: 0,
                    mtime_ns,
                    exec: false,
                },
                source_path: Some(path.to_path_buf()),
                inline_bytes: None,
            });
            let mut dir_entries: Vec<_> = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
            dir_entries.sort_by_key(|e| e.file_name());
            for child in dir_entries {
                let child_name = child.file_name().to_string_lossy().into_owned();
                let child_rel = format!("{rel_prefix}/{child_name}");
                visit(
                    &child.path(),
                    &child_rel,
                    follow_symlinks,
                    items,
                    skipped,
                    total_bytes,
                    max_file_bytes,
                )?;
            }
        } else {
            let size = meta.len();
            #[cfg(unix)]
            let exec = {
                use std::os::unix::fs::PermissionsExt;
                (meta.permissions().mode() & 0o100) != 0
            };
            #[cfg(not(unix))]
            let exec = false;

            let kind = if size < ARENA_FILE_THRESHOLD {
                entry_kind::SMALL_FILE
            } else {
                entry_kind::LARGE_FILE
            };
            let idx = items.len() as u32;
            *total_bytes = total_bytes.saturating_add(size);
            if size > *max_file_bytes {
                *max_file_bytes = size;
            }
            items.push(LocalSendItem {
                entry: ManifestEntry {
                    index: idx,
                    kind,
                    rel_path: rel_prefix.to_string(),
                    size,
                    mtime_ns,
                    exec,
                },
                source_path: Some(path.to_path_buf()),
                inline_bytes: None,
            });
        }
        Ok(())
    }

    for root in paths {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".into());
        if top_level_names.len() < MAX_TOP_LEVEL_NAMES {
            top_level_names.push(name.clone());
        }
        visit(
            root,
            &name,
            follow_symlinks,
            &mut items,
            &mut skipped,
            &mut total_bytes,
            &mut max_file_bytes,
        )?;
    }

    let manifest_root = compute_manifest_root_for_items(&transfer_id, &items)?;
    Ok(PreparedTransfer {
        transfer_id,
        kind: transfer_kind::FILE,
        manifest_root,
        items,
        total_bytes,
        max_file_bytes,
        top_level_names,
        skipped_symlinks_or_special: skipped,
        preview,
    })
}

/// Prepare a pure text payload transfer (uses Arena flow, receiver displays without touching disk §5.4).
pub fn prepare_text_for_send(
    transfer_id: [u8; 16],
    text: String,
    is_clipboard: bool,
) -> Result<PreparedTransfer, TransportError> {
    let bytes = text.into_bytes();
    let snippet_len = bytes.len().min(nearlane_proto::MAX_PREVIEW_TEXT_BYTES);
    // Ensure UTF-8 boundary for snippet
    let mut end = snippet_len;
    while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() {
        end -= 1;
    }
    let preview = Some(Preview {
        kind: preview_kind::TEXT_SNIPPET,
        data: bytes[..end].to_vec(),
    });
    let size = bytes.len() as u64;
    let items = vec![LocalSendItem {
        entry: ManifestEntry {
            index: 0,
            kind: entry_kind::SMALL_FILE,
            rel_path: "text.txt".into(),
            size,
            mtime_ns: 0,
            exec: false,
        },
        source_path: None,
        inline_bytes: Some(bytes),
    }];
    let manifest_root = compute_manifest_root_for_items(&transfer_id, &items)?;
    Ok(PreparedTransfer {
        transfer_id,
        kind: if is_clipboard {
            transfer_kind::CLIPBOARD
        } else {
            transfer_kind::TEXT
        },
        manifest_root,
        items,
        total_bytes: size,
        max_file_bytes: size,
        top_level_names: vec!["text.txt".into()],
        skipped_symlinks_or_special: 0,
        preview,
    })
}

fn build_manifest_pages(transfer_id: &[u8; 16], items: &[LocalSendItem]) -> Vec<ManifestPage> {
    if items.is_empty() {
        return vec![ManifestPage {
            transfer_id: *transfer_id,
            page_seq: 0,
            is_last: true,
            entries: Vec::new(),
        }];
    }
    let chunks: Vec<_> = items.chunks(MAX_MANIFEST_PAGE_ENTRIES).collect();
    let total = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, slice)| ManifestPage {
            transfer_id: *transfer_id,
            page_seq: i as u32,
            is_last: i + 1 == total,
            entries: slice.iter().map(|it| it.entry.clone()).collect(),
        })
        .collect()
}

fn compute_manifest_root_for_items(
    transfer_id: &[u8; 16],
    items: &[LocalSendItem],
) -> Result<[u8; 32], TransportError> {
    let pages = build_manifest_pages(transfer_id, items);
    let mut encoded = Vec::with_capacity(pages.len());
    for p in &pages {
        encoded.push(WireFrame::ManifestPage(p.clone()).encode()?);
    }
    let refs: Vec<&[u8]> = encoded.iter().map(|v| v.as_slice()).collect();
    Ok(compute_manifest_root(&refs))
}

/// Sender outcome returned after `SessionCommitAck`.
#[derive(Debug, Clone)]
pub struct SendResult {
    pub ack: SessionCommitAck,
    pub skipped_local: u64,
    pub elapsed_secs: f64,
    pub bytes_sent: u64,
}

/// Send a prepared transfer over a multi-path `Link` (§5.4–5.6).
pub async fn send_transfer_session(
    link: &MultiPathLink,
    transfer: &PreparedTransfer,
    progress_tx: Option<mpsc::UnboundedSender<TransferProgressEvent>>,
) -> Result<SendResult, TransportError> {
    let primary = link.primary_path()?;
    let total_entries = transfer.items.len() as u64;

    // 1. Send SessionOffer on primary control stream
    let offer = SessionOffer {
        transfer_id: transfer.transfer_id,
        manifest_root: transfer.manifest_root,
        kind: transfer.kind,
        total_entries,
        total_bytes: transfer.total_bytes,
        max_file_bytes: transfer.max_file_bytes,
        top_level_names: transfer.top_level_names.clone(),
        preview: transfer.preview.clone(),
    };
    with_timeout(
        CONTROL_IO_TIMEOUT,
        "sending SessionOffer",
        primary.send_control(&WireFrame::SessionOffer(offer)),
    )
    .await?;

    let approval_wait_started = Instant::now();
    emit_progress(
        &progress_tx,
        transfer.transfer_id,
        TransferPhase::WaitingApproval,
        0,
        transfer.total_bytes,
        0,
        total_entries,
        0,
        approval_wait_started,
    );

    // 2. Wait for SessionVerdict (bounded > 60s Guest approval TTL)
    let verdict = match with_timeout(
        VERDICT_TIMEOUT,
        "waiting for peer approval / SessionVerdict",
        primary.recv_control(),
    )
    .await?
    {
        Some(WireFrame::SessionVerdict(v)) => v,
        Some(WireFrame::Error(e)) => {
            return Err(TransportError::RemoteError {
                code: e.code,
                detail: e.detail,
            });
        }
        Some(WireFrame::Cancel(c)) => return Err(TransportError::Cancelled { reason: c.reason }),
        _ => return Err(TransportError::Proto(nearlane_proto::ProtoError::UnexpectedEof)),
    };
    if verdict.code != verdict_code::ACCEPTED {
        return Err(TransportError::VerdictRejected {
            code: verdict.code,
            missing_bytes: verdict.missing_bytes,
        });
    }

    // Measure actual transfer speed starting after peer acceptance.
    let started = Instant::now();

    // 3. Send Manifest stream (tag 0x03) on primary connection
    let pages = build_manifest_pages(&transfer.transfer_id, &transfer.items);
    with_timeout(CONTROL_IO_TIMEOUT, "sending Manifest stream", async {
        let mut uni = primary.connection.open_uni().await?;
        uni.write_all(&[stream_tag::MANIFEST]).await?;
        for page in &pages {
            write_envelope_async(
                &mut uni,
                frame_type::MANIFEST_PAGE,
                page,
                MAX_BULK_FRAME_BYTES,
            )
            .await?;
        }
        uni.finish()?;
        Ok(())
    })
    .await?;

    // 4. Read ResumeState stream (tag 0x04) sent back by receiver
    let (completed_small, completed_chunks) = with_timeout(
        CONTROL_IO_TIMEOUT,
        "reading ResumeState from receiver",
        read_resume_state_stream(&primary.connection),
    )
    .await?;
    debug!(
        small_skipped = completed_small.len(),
        large_files_with_resume = completed_chunks.len(),
        "received resume state"
    );

    // Account for directories + already-resumed entries so progress starts accurately.
    let mut bytes_sent: u64 = 0;
    let mut resumed_bytes: u64 = 0;
    let mut entries_completed: u64 = 0;

    for item in &transfer.items {
        match item.entry.kind {
            entry_kind::DIRECTORY => {
                entries_completed += 1;
            }
            entry_kind::SMALL_FILE if completed_small.contains(&item.entry.index) => {
                bytes_sent += item.entry.size;
                resumed_bytes += item.entry.size;
                entries_completed += 1;
            }
            _ => {}
        }
    }

    // 5. Prepare large-file chunk plan up front so resumed large-file bytes are included in initial progress.
    let mut chunk_keys = Vec::new();
    let mut chunk_sizes: HashMap<ChunkKey, u64> = HashMap::new();
    let mut remaining_chunks_per_file: HashMap<u32, u32> = HashMap::new();
    let mut large_file_hashes: HashMap<u32, Vec<[u8; 32]>> = HashMap::new();
    let item_by_index: HashMap<u32, &LocalSendItem> =
        transfer.items.iter().map(|it| (it.entry.index, it)).collect();

    for item in &transfer.items {
        if item.entry.kind != entry_kind::LARGE_FILE {
            continue;
        }
        let num_chunks = item.entry.size.div_ceil(CHUNK_SIZE as u64) as u32;
        if num_chunks == 0 {
            entries_completed += 1;
            large_file_hashes.insert(item.entry.index, Vec::new());
            continue;
        }
        let mut hashes = vec![[0u8; 32]; num_chunks as usize];
        let done_set = completed_chunks.get(&item.entry.index);
        let mut remaining = 0u32;
        for cidx in 0..num_chunks {
            let csize = chunk_byte_len(item.entry.size, cidx);
            if done_set.map(|s| s.contains(&cidx)).unwrap_or(false) {
                // §5.5: Re-read and hash skipped chunks to include in FileSeal so silent source mutation is detected!
                let buf = read_file_chunk(item, cidx)?;
                hashes[cidx as usize] = *blake3::hash(&buf).as_bytes();
                bytes_sent += csize;
                resumed_bytes += csize;
            } else {
                let key = ChunkKey {
                    file_index: item.entry.index,
                    chunk_index: cidx,
                };
                chunk_keys.push(key);
                chunk_sizes.insert(key, csize);
                remaining += 1;
            }
        }
        if remaining == 0 {
            entries_completed += 1;
        } else {
            remaining_chunks_per_file.insert(item.entry.index, remaining);
        }
        large_file_hashes.insert(item.entry.index, hashes);
    }

    emit_progress(
        &progress_tx,
        transfer.transfer_id,
        TransferPhase::Transferring,
        bytes_sent,
        transfer.total_bytes,
        entries_completed,
        total_entries,
        0,
        started,
    );

    // 6. Pack small files into <= 4 MiB Arena batches and send on uni stream tag 0x01
    let mut arena_seq: u32 = 0;
    let mut cur_entries: Vec<ArenaEntry> = Vec::new();
    let mut cur_payload: Vec<u8> = Vec::new();

    for item in &transfer.items {
        if item.entry.kind != entry_kind::SMALL_FILE {
            continue;
        }
        if completed_small.contains(&item.entry.index) {
            continue;
        }
        let data = if let Some(ref inline) = item.inline_bytes {
            inline.clone()
        } else if let Some(ref p) = item.source_path {
            fs::read(p)?
        } else {
            Vec::new()
        };

        if !cur_entries.is_empty()
            && (cur_payload.len() + data.len()) > ARENA_MAX_PAYLOAD as usize
        {
            send_arena_batch(
                link,
                transfer.transfer_id,
                arena_seq,
                &cur_entries,
                &cur_payload,
            )
            .await?;
            bytes_sent += cur_payload.len() as u64;
            entries_completed += cur_entries.len() as u64;
            emit_progress(
                &progress_tx,
                transfer.transfer_id,
                TransferPhase::Transferring,
                bytes_sent,
                transfer.total_bytes,
                entries_completed,
                total_entries,
                bytes_sent.saturating_sub(resumed_bytes),
                started,
            );
            arena_seq += 1;
            cur_entries.clear();
            cur_payload.clear();
        }

        let offset = cur_payload.len() as u32;
        cur_payload.extend_from_slice(&data);
        cur_entries.push(ArenaEntry {
            file_index: item.entry.index,
            offset,
            len: data.len() as u32,
        });
    }

    if !cur_entries.is_empty() {
        send_arena_batch(
            link,
            transfer.transfer_id,
            arena_seq,
            &cur_entries,
            &cur_payload,
        )
        .await?;
        bytes_sent += cur_payload.len() as u64;
        entries_completed += cur_entries.len() as u64;
        emit_progress(
            &progress_tx,
            transfer.transfer_id,
            TransferPhase::Transferring,
            bytes_sent,
            transfer.total_bytes,
            entries_completed,
            total_entries,
            bytes_sent.saturating_sub(resumed_bytes),
            started,
        );
    }

    // 7. Send large files in 4 MiB chunks via multi-path ChunkScheduler
    if !chunk_keys.is_empty() {
        let initial_paths: Vec<(u32, f64)> = link
            .live_paths()
            .into_iter()
            .map(|p| (p.path_id, p.metrics.read().ema_bytes_per_sec))
            .collect();
        let mut scheduler = ChunkScheduler::new(chunk_keys, initial_paths);
        let mut acked_chunks: HashSet<ChunkKey> = HashSet::new();
        let mut chunk_retries: HashMap<ChunkKey, u32> = HashMap::new();
        let mut last_send_err: Option<TransportError> = None;

        while !scheduler.is_complete() {
            // Dispatch up to concurrency cap from scheduler across live paths
            let mut batch_tasks = Vec::new();
            while batch_tasks.len() < 8 {
                let Some(assign) = scheduler.next_assignment() else {
                    break;
                };
                let item = item_by_index[&assign.key.file_index];
                let data = read_file_chunk(item, assign.key.chunk_index)?;
                let chunk_hash = *blake3::hash(&data).as_bytes();
                if let Some(vec) = large_file_hashes.get_mut(&assign.key.file_index) {
                    vec[assign.key.chunk_index as usize] = chunk_hash;
                }
                let Some(path) = link.get_path(assign.path_id) else {
                    scheduler.mark_path_down(assign.path_id);
                    continue;
                };
                let tid = transfer.transfer_id;
                let key = assign.key;
                batch_tasks.push(tokio::spawn(async move {
                    let t0 = Instant::now();
                    let res = with_timeout(
                        TRANSFER_STALL_TIMEOUT,
                        "sending file chunk to receiver",
                        send_single_chunk(&path.connection, tid, key, chunk_hash, &data),
                    )
                    .await;
                    let dt = t0.elapsed().as_secs_f64();
                    (assign.path_id, key, data.len() as u64, dt, res)
                }));
            }

            if batch_tasks.is_empty() {
                return Err(last_send_err.unwrap_or(TransportError::NoLivePaths));
            }

            // Await stream sends and corresponding ChunkAcks on primary control stream
            let mut expected_acks = 0usize;
            for task in batch_tasks {
                match task.await {
                    Ok((pid, _key, len, dt, Ok(()))) => {
                        if let Some(p) = link.get_path(pid) {
                            p.metrics.write().record_transfer(len, dt);
                            scheduler.update_path_ema(pid, p.metrics.read().ema_bytes_per_sec);
                        }
                        expected_acks += 1;
                    }
                    Ok((pid, key, _, _, Err(e))) => {
                        warn!(path = pid, chunk = key.chunk_index, error = %e, "chunk send failed; failing over");
                        scheduler.mark_path_down(pid);
                        match link.mark_path_down(pid).await {
                            Ok(_) => {
                                last_send_err = Some(e);
                            }
                            Err(_) => {
                                return Err(e);
                            }
                        }
                    }
                    Err(e) => {
                        return Err(TransportError::PathBindingFailed(format!(
                            "chunk send worker panicked: {e}"
                        )));
                    }
                }
            }

            if expected_acks == 0 {
                if link.live_paths().is_empty() {
                    return Err(last_send_err.unwrap_or(TransportError::NoLivePaths));
                }
                continue;
            }

            let ctrl = link.primary_path()?;
            for _ in 0..expected_acks {
                match with_timeout(
                    TRANSFER_STALL_TIMEOUT,
                    "waiting for ChunkAck from receiver",
                    ctrl.recv_control(),
                )
                .await?
                {
                    Some(WireFrame::ChunkAck(ack)) => {
                        let key = ChunkKey {
                            file_index: ack.file_index,
                            chunk_index: ack.chunk_index,
                        };
                        if ack.verified {
                            scheduler.ack_chunk(key);
                            if acked_chunks.insert(key) {
                                bytes_sent += chunk_sizes.get(&key).copied().unwrap_or(0);
                                if let Some(rem) = remaining_chunks_per_file.get_mut(&key.file_index) {
                                    *rem = rem.saturating_sub(1);
                                    if *rem == 0 {
                                        entries_completed += 1;
                                    }
                                }
                                emit_progress(
                                    &progress_tx,
                                    transfer.transfer_id,
                                    TransferPhase::Transferring,
                                    bytes_sent,
                                    transfer.total_bytes,
                                    entries_completed,
                                    total_entries,
                                    bytes_sent.saturating_sub(resumed_bytes),
                                    started,
                                );
                            }
                        } else {
                            let retries = chunk_retries.entry(key).or_insert(0);
                            *retries += 1;
                            if *retries > MAX_UNIT_RETRIES {
                                return Err(TransportError::RemoteError {
                                    code: error_code::HASH_MISMATCH,
                                    detail: format!(
                                        "chunk {} of file {} failed hash verification {} times",
                                        key.chunk_index, key.file_index, MAX_UNIT_RETRIES
                                    ),
                                });
                            }
                            scheduler.requeue_chunk(key);
                        }
                    }
                    Some(WireFrame::Cancel(c)) => {
                        return Err(TransportError::Cancelled { reason: c.reason });
                    }
                    Some(WireFrame::Error(e)) => {
                        return Err(TransportError::RemoteError {
                            code: e.code,
                            detail: e.detail,
                        });
                    }
                    _ => {
                        return Err(TransportError::Proto(
                            nearlane_proto::ProtoError::UnexpectedEof,
                        ));
                    }
                }
            }
        }
    }

    // 8. Send FileSeal for every large file (handles HashListRequest if receiver detects mismatch!)
    let ctrl = link.primary_path()?;
    for (file_index, hashes) in &large_file_hashes {
        let root = compute_hashlist_root(hashes);
        with_timeout(
            CONTROL_IO_TIMEOUT,
            "sending FileSeal",
            ctrl.send_control(&WireFrame::FileSeal(FileSeal {
                transfer_id: transfer.transfer_id,
                file_index: *file_index,
                chunk_count: hashes.len() as u32,
                hashlist_root: root,
            })),
        )
        .await?;
    }

    // 9. Send SessionCommit and await SessionCommitAck (or handle HashListRequest before ack)
    with_timeout(
        CONTROL_IO_TIMEOUT,
        "sending SessionCommit",
        ctrl.send_control(&WireFrame::SessionCommit(SessionCommit {
            transfer_id: transfer.transfer_id,
        })),
    )
    .await?;

    emit_progress(
        &progress_tx,
        transfer.transfer_id,
        TransferPhase::Committing,
        bytes_sent.min(transfer.total_bytes),
        transfer.total_bytes,
        entries_completed.min(total_entries),
        total_entries,
        bytes_sent.saturating_sub(resumed_bytes),
        started,
    );

    loop {
        match with_timeout(
            COMMIT_ACK_TIMEOUT,
            "waiting for receiver SessionCommitAck",
            ctrl.recv_control(),
        )
        .await?
        {
            Some(WireFrame::SessionCommitAck(ack)) => {
                emit_progress(
                    &progress_tx,
                    transfer.transfer_id,
                    TransferPhase::Committing,
                    transfer.total_bytes,
                    transfer.total_bytes,
                    total_entries,
                    total_entries,
                    bytes_sent.saturating_sub(resumed_bytes),
                    started,
                );
                return Ok(SendResult {
                    ack,
                    skipped_local: transfer.skipped_symlinks_or_special,
                    elapsed_secs: started.elapsed().as_secs_f64(),
                    bytes_sent,
                });
            }
            Some(WireFrame::HashListRequest(req)) => {
                // Stream FileHashList pages (tag 0x05) per §5.5
                if let Some(hashes) = large_file_hashes.get(&req.file_index) {
                    with_timeout(CONTROL_IO_TIMEOUT, "sending FileHashList", async {
                        let mut uni = ctrl.connection.open_uni().await?;
                        uni.write_all(&[stream_tag::FILE_HASHLIST]).await?;
                        let chunks_of_hashes: Vec<_> =
                            hashes.chunks(MAX_HASHLIST_PAGE_ITEMS).collect();
                        let total_pages = chunks_of_hashes.len();
                        for (pi, slice) in chunks_of_hashes.into_iter().enumerate() {
                            let page = FileHashListPage {
                                transfer_id: transfer.transfer_id,
                                file_index: req.file_index,
                                start_chunk: (pi * MAX_HASHLIST_PAGE_ITEMS) as u32,
                                is_last: pi + 1 == total_pages,
                                hashes: slice.to_vec(),
                            };
                            write_envelope_async(
                                &mut uni,
                                frame_type::FILE_HASHLIST_PAGE,
                                &page,
                                MAX_BULK_FRAME_BYTES,
                            )
                            .await?;
                        }
                        uni.finish()?;
                        Ok(())
                    })
                    .await?;
                }
            }
            Some(WireFrame::Cancel(c)) => {
                return Err(TransportError::Cancelled { reason: c.reason });
            }
            Some(WireFrame::Error(e)) => {
                return Err(TransportError::RemoteError {
                    code: e.code,
                    detail: e.detail,
                });
            }
            _ => {
                return Err(TransportError::Proto(
                    nearlane_proto::ProtoError::UnexpectedEof,
                ));
            }
        }
    }
}

fn chunk_byte_len(file_size: u64, chunk_index: u32) -> u64 {
    let offset = (chunk_index as u64) * (CHUNK_SIZE as u64);
    file_size.saturating_sub(offset).min(CHUNK_SIZE as u64)
}

fn read_file_chunk(item: &LocalSendItem, chunk_index: u32) -> Result<Vec<u8>, TransportError> {
    let offset = (chunk_index as u64) * (CHUNK_SIZE as u64);
    let len = ((item.entry.size - offset).min(CHUNK_SIZE as u64)) as usize;
    let Some(ref path) = item.source_path else {
        return Ok(Vec::new());
    };
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

async fn send_arena_batch(
    link: &MultiPathLink,
    transfer_id: [u8; 16],
    arena_seq: u32,
    entries: &[ArenaEntry],
    payload: &[u8],
) -> Result<(), TransportError> {
    let batch_hash = *blake3::hash(payload).as_bytes();
    let header = ArenaHeader {
        transfer_id,
        arena_seq,
        payload_bytes: payload.len() as u32,
        batch_hash,
        entries: entries.to_vec(),
    };
    for attempt in 0..=MAX_UNIT_RETRIES {
        let primary = link.primary_path()?;
        with_timeout(TRANSFER_STALL_TIMEOUT, "sending Arena batch", async {
            let mut uni = primary.connection.open_uni().await?;
            uni.write_all(&[stream_tag::ARENA]).await?;
            write_envelope_async(&mut uni, frame_type::ARENA_HEADER, &header, MAX_BULK_FRAME_BYTES)
                .await?;
            uni.write_all(payload).await?;
            uni.finish()?;
            Ok(())
        })
        .await?;

        match with_timeout(
            TRANSFER_STALL_TIMEOUT,
            "waiting for ArenaAck from receiver",
            primary.recv_control(),
        )
        .await?
        {
            Some(WireFrame::ArenaAck(ack)) if ack.arena_seq == arena_seq => {
                if ack.verified {
                    return Ok(());
                }
                warn!(arena_seq, attempt, "Arena batch hash mismatch; retransmitting");
            }
            Some(WireFrame::Cancel(c)) => return Err(TransportError::Cancelled { reason: c.reason }),
            Some(WireFrame::Error(e)) => {
                return Err(TransportError::RemoteError {
                    code: e.code,
                    detail: e.detail,
                });
            }
            _ => return Err(TransportError::Proto(nearlane_proto::ProtoError::UnexpectedEof)),
        }
    }
    Err(TransportError::RemoteError {
        code: error_code::HASH_MISMATCH,
        detail: format!("arena batch {arena_seq} failed hash verification {MAX_UNIT_RETRIES} times"),
    })
}

async fn send_single_chunk(
    conn: &quinn::Connection,
    transfer_id: [u8; 16],
    key: ChunkKey,
    chunk_hash: [u8; 32],
    data: &[u8],
) -> Result<(), TransportError> {
    let header = ChunkHeader {
        transfer_id,
        file_index: key.file_index,
        chunk_index: key.chunk_index,
        chunk_len: data.len() as u32,
        chunk_hash,
    };
    let mut uni = conn.open_uni().await?;
    uni.write_all(&[stream_tag::CHUNK]).await?;
    write_envelope_async(&mut uni, frame_type::CHUNK_HEADER, &header, MAX_CONTROL_FRAME_BYTES)
        .await?;
    uni.write_all(data).await?;
    uni.finish()?;
    Ok(())
}

async fn read_resume_state_stream(
    conn: &quinn::Connection,
) -> Result<(HashSet<u32>, HashMap<u32, HashSet<u32>>), TransportError> {
    let mut uni = conn.accept_uni().await?;
    let mut tag = [0u8; 1];
    uni.read_exact(&mut tag).await?;
    if tag[0] != stream_tag::RESUME_STATE {
        return Err(TransportError::PathBindingFailed(format!(
            "expected RESUME_STATE stream 0x04, got 0x{:02x}",
            tag[0]
        )));
    }
    let mut small_done = HashSet::new();
    let mut large_done: HashMap<u32, HashSet<u32>> = HashMap::new();
    loop {
        let Some(raw) = nearlane_proto::read_envelope_async(&mut uni, MAX_BULK_FRAME_BYTES).await?
        else {
            break;
        };
        if let WireFrame::ResumeStatePage(page) = WireFrame::decode(raw)? {
            for (byte_i, &b) in page.small_file_bitmap.iter().enumerate() {
                for bit in 0..8 {
                    if (b & (1 << bit)) != 0 {
                        small_done.insert(page.small_file_bitmap_offset + (byte_i as u32) * 8 + bit);
                    }
                }
            }
            for lf in page.large_files {
                let set = large_done.entry(lf.file_index).or_default();
                for (byte_i, &b) in lf.chunk_bitmap.iter().enumerate() {
                    for bit in 0..8 {
                        if (b & (1 << bit)) != 0 {
                            set.insert((byte_i as u32) * 8 + bit);
                        }
                    }
                }
            }
            if page.is_last {
                break;
            }
        }
    }
    Ok((small_done, large_done))
}

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    tx: &Option<mpsc::UnboundedSender<TransferProgressEvent>>,
    transfer_id: [u8; 16],
    phase: TransferPhase,
    bytes_transferred: u64,
    total_bytes: u64,
    entries_completed: u64,
    total_entries: u64,
    session_bytes: u64,
    started: Instant,
) {
    if let Some(tx) = tx {
        let dt = started.elapsed().as_secs_f64().max(0.001);
        let speed = if session_bytes == 0 {
            0
        } else {
            (session_bytes as f64 / dt) as u64
        };
        let _ = tx.send(TransferProgressEvent {
            transfer_id,
            phase,
            bytes_transferred,
            total_bytes,
            entries_completed,
            total_entries,
            speed_bytes_per_sec: speed,
        });
    }
}

/// Decision returned by receiver policy callback for an incoming `SessionOffer`.
#[derive(Debug, Clone)]
pub enum OfferDecision {
    Accept {
        dest_root: PathBuf,
        private_staging_base: Option<PathBuf>,
        target_mode: StorageTargetMode,
        conflict_policy: ConflictPolicy,
        security_policy: SecurityMetadataPolicy,
        space_reserve_bytes: u64,
    },
    Reject {
        verdict_code: u16,
        missing_bytes: u64,
    },
}

/// Outcome returned when a receive session finishes.
#[derive(Debug, Clone)]
pub enum ReceiveOutcome {
    FilesCommitted(SessionCommitAck),
    TextReceived {
        transfer_id: [u8; 16],
        kind: u16,
        text: String,
    },
}

/// Receive a single session on `link` after `SessionOffer` has been read from the control stream.
///
/// Guarantees that any local receiver error (storage failure, stall timeout, broken stream, quota
/// violation) sends a `WireFrame::Error` back to the sender before returning so neither side hangs.
pub async fn receive_transfer_session(
    link: &MultiPathLink,
    offer: SessionOffer,
    decision: OfferDecision,
    progress_tx: Option<mpsc::UnboundedSender<TransferProgressEvent>>,
) -> Result<ReceiveOutcome, TransportError> {
    let tid = offer.transfer_id;
    let res = receive_transfer_session_inner(link, offer, decision, progress_tx).await;
    if let Err(ref err) = res {
        let notify_code = match err {
            TransportError::RemoteError { .. }
            | TransportError::Cancelled { .. }
            | TransportError::VerdictRejected { .. } => None,
            TransportError::Storage(nearlane_storage::StorageError::QuotaExceeded(_)) => {
                Some(error_code::QUOTA_EXCEEDED)
            }
            TransportError::Storage(_) | TransportError::Io(_) => Some(error_code::STORAGE_FAILED),
            TransportError::Timeout(_) => Some(error_code::SESSION_TIMEOUT),
            TransportError::Proto(_) | TransportError::PathBindingFailed(_) => {
                Some(error_code::PROTOCOL_VIOLATION)
            }
            _ => None,
        };
        if let Some(code) = notify_code {
            if let Ok(primary) = link.primary_path() {
                let frame = WireFrame::Error(ErrorFrame {
                    code,
                    transfer_id: Some(tid),
                    detail: err.to_string(),
                });
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    primary.send_control(&frame),
                )
                .await;
            }
        }
    }
    res
}

async fn receive_transfer_session_inner(
    link: &MultiPathLink,
    offer: SessionOffer,
    decision: OfferDecision,
    progress_tx: Option<mpsc::UnboundedSender<TransferProgressEvent>>,
) -> Result<ReceiveOutcome, TransportError> {
    let started = Instant::now();
    let primary = link.primary_path()?;

    let (
        dest_root,
        private_staging_base,
        target_mode,
        conflict_policy,
        security_policy,
        space_reserve_bytes,
    ) = match decision {
        OfferDecision::Accept {
            dest_root,
            private_staging_base,
            target_mode,
            conflict_policy,
            security_policy,
            space_reserve_bytes,
        } => (
            dest_root,
            private_staging_base,
            target_mode,
            conflict_policy,
            security_policy,
            space_reserve_bytes,
        ),
        OfferDecision::Reject {
            verdict_code,
            missing_bytes,
        } => {
            let _ = with_timeout(
                CONTROL_IO_TIMEOUT,
                "sending SessionVerdict(Reject)",
                primary.send_control(&WireFrame::SessionVerdict(SessionVerdict {
                    transfer_id: offer.transfer_id,
                    code: verdict_code,
                    missing_bytes,
                })),
            )
            .await;
            return Err(TransportError::VerdictRejected {
                code: verdict_code,
                missing_bytes,
            });
        }
    };

    let is_text = offer.kind == transfer_kind::TEXT || offer.kind == transfer_kind::CLIPBOARD;

    let mut storage_opt = if is_text {
        None
    } else {
        match ReceiveStorageSession::open_or_resume(
            offer.transfer_id,
            offer.manifest_root,
            dest_root,
            private_staging_base,
            offer.total_entries,
            offer.total_bytes,
            offer.max_file_bytes,
            target_mode,
            conflict_policy,
            security_policy,
            space_reserve_bytes,
        ) {
            Ok(s) => Some(s),
            Err(nearlane_storage::StorageError::InsufficientSpace { missing_bytes }) => {
                let _ = with_timeout(
                    CONTROL_IO_TIMEOUT,
                    "sending SessionVerdict(InsufficientSpace)",
                    primary.send_control(&WireFrame::SessionVerdict(SessionVerdict {
                        transfer_id: offer.transfer_id,
                        code: verdict_code::INSUFFICIENT_SPACE,
                        missing_bytes,
                    })),
                )
                .await;
                return Err(TransportError::VerdictRejected {
                    code: verdict_code::INSUFFICIENT_SPACE,
                    missing_bytes,
                });
            }
            Err(nearlane_storage::StorageError::FileTooLarge { .. }) => {
                let _ = with_timeout(
                    CONTROL_IO_TIMEOUT,
                    "sending SessionVerdict(FileTooLarge)",
                    primary.send_control(&WireFrame::SessionVerdict(SessionVerdict {
                        transfer_id: offer.transfer_id,
                        code: verdict_code::FILE_TOO_LARGE,
                        missing_bytes: 0,
                    })),
                )
                .await;
                return Err(TransportError::VerdictRejected {
                    code: verdict_code::FILE_TOO_LARGE,
                    missing_bytes: 0,
                });
            }
            Err(e) => return Err(TransportError::Storage(e)),
        }
    };

    // Send Accepted verdict
    with_timeout(
        CONTROL_IO_TIMEOUT,
        "sending SessionVerdict(Accepted)",
        primary.send_control(&WireFrame::SessionVerdict(SessionVerdict {
            transfer_id: offer.transfer_id,
            code: verdict_code::ACCEPTED,
            missing_bytes: 0,
        })),
    )
    .await?;

    // Receive Manifest stream (tag 0x03)
    with_timeout(CONTROL_IO_TIMEOUT, "receiving Manifest stream", async {
        let mut uni = primary.connection.accept_uni().await?;
        let mut tag = [0u8; 1];
        uni.read_exact(&mut tag).await?;
        if tag[0] != stream_tag::MANIFEST {
            return Err(TransportError::PathBindingFailed(format!(
                "expected MANIFEST stream 0x03, got 0x{:02x}",
                tag[0]
            )));
        }
        loop {
            let Some(raw) =
                nearlane_proto::read_envelope_async(&mut uni, MAX_BULK_FRAME_BYTES).await?
            else {
                break;
            };
            if let WireFrame::ManifestPage(page) = WireFrame::decode(raw)? {
                let is_last = page.is_last;
                if let Some(ref mut st) = storage_opt {
                    st.ingest_manifest_entries(page.entries, offer.manifest_root)?;
                }
                if is_last {
                    break;
                }
            }
        }
        Ok(())
    })
    .await?;

    // Send ResumeState stream (tag 0x04) back to sender
    with_timeout(CONTROL_IO_TIMEOUT, "sending ResumeState stream", async {
        let resume_page = if let Some(ref st) = storage_opt {
            build_resume_state_page(offer.transfer_id, &st.journal)
        } else {
            ResumeStatePage {
                transfer_id: offer.transfer_id,
                page_seq: 0,
                is_last: true,
                small_file_bitmap_offset: 0,
                small_file_bitmap: Vec::new(),
                large_files: Vec::new(),
            }
        };
        let mut uni = primary.connection.open_uni().await?;
        uni.write_all(&[stream_tag::RESUME_STATE]).await?;
        write_envelope_async(
            &mut uni,
            frame_type::RESUME_STATE_PAGE,
            &resume_page,
            MAX_BULK_FRAME_BYTES,
        )
        .await?;
        uni.finish()?;
        Ok(())
    })
    .await?;

    // Compute resumed baseline & per-file remaining chunk counts for accurate progress
    let mut bytes_received: u64 = 0;
    let mut resumed_bytes: u64 = 0;
    let mut entries_completed: u64 = 0;
    let mut large_chunks_remaining: HashMap<u32, u32> = HashMap::new();
    let mut received_chunk_keys: HashSet<ChunkKey> = HashSet::new();
    if let Some(ref st) = storage_opt {
        for entry in st.journal.entries.values() {
            match entry.kind {
                entry_kind::DIRECTORY => {
                    entries_completed += 1;
                }
                entry_kind::SMALL_FILE
                    if st.journal.completed_small_files.contains(&entry.index) =>
                {
                    bytes_received += entry.size;
                    resumed_bytes += entry.size;
                    entries_completed += 1;
                }
                entry_kind::LARGE_FILE => {
                    let num_chunks = entry.size.div_ceil(CHUNK_SIZE as u64) as u32;
                    let done_map = st.journal.completed_chunks.get(&entry.index);
                    let mut remaining = 0u32;
                    for cidx in 0..num_chunks {
                        if done_map.map(|m| m.contains_key(&cidx)).unwrap_or(false) {
                            let csize = chunk_byte_len(entry.size, cidx);
                            bytes_received += csize;
                            resumed_bytes += csize;
                            received_chunk_keys.insert(ChunkKey {
                                file_index: entry.index,
                                chunk_index: cidx,
                            });
                        } else {
                            remaining += 1;
                        }
                    }
                    if remaining == 0 {
                        entries_completed += 1;
                    } else {
                        large_chunks_remaining.insert(entry.index, remaining);
                    }
                }
                _ => {}
            }
        }
    }

    emit_progress(
        &progress_tx,
        offer.transfer_id,
        TransferPhase::Transferring,
        bytes_received,
        offer.total_bytes,
        entries_completed,
        offer.total_entries,
        0,
        started,
    );

    // Receive data streams concurrently while listening for FileSeal / SessionCommit / Cancel on control stream
    let (data_tx, mut data_rx) = mpsc::channel::<IncomingDataEvent>(32);

    let mut accept_handles = Vec::new();
    for path in link.live_paths() {
        let conn = path.connection.clone();
        let tx = data_tx.clone();
        accept_handles.push(tokio::spawn(async move {
            while let Ok(mut uni) = conn.accept_uni().await {
                let tx_inner = tx.clone();
                tokio::spawn(async move {
                    match read_incoming_data_stream(&mut uni).await {
                        Ok(Some(unit)) => {
                            let _ = tx_inner.send(IncomingDataEvent::Unit(unit)).await;
                        }
                        Ok(None) => {}
                        Err(e) => {
                            let _ = tx_inner
                                .send(IncomingDataEvent::StreamError(e.to_string()))
                                .await;
                        }
                    }
                });
            }
        }));
    }
    let _accept_guard = AbortOnDrop(accept_handles);
    drop(data_tx);

    let mut received_text = String::new();
    let mut pending_seals: BTreeMap<u32, FileSeal> = BTreeMap::new();
    let mut commit_requested = false;

    let stall_sleep = tokio::time::sleep(TRANSFER_STALL_TIMEOUT);
    tokio::pin!(stall_sleep);

    loop {
        if commit_requested && data_rx.is_empty() {
            // Verify all pending FileSeals
            for (fidx, seal) in &pending_seals {
                if let Some(ref mut st) = storage_opt {
                    let ok = st.verify_file_seal(*fidx, seal.chunk_count, seal.hashlist_root)?;
                    if !ok {
                        info!(file_index = fidx, "FileSeal mismatch; requesting FileHashList");
                        with_timeout(
                            CONTROL_IO_TIMEOUT,
                            "sending HashListRequest",
                            primary.send_control(&WireFrame::HashListRequest(HashListRequest {
                                transfer_id: offer.transfer_id,
                                file_index: *fidx,
                            })),
                        )
                        .await?;
                    }
                }
            }

            emit_progress(
                &progress_tx,
                offer.transfer_id,
                TransferPhase::Committing,
                bytes_received.min(offer.total_bytes),
                offer.total_bytes,
                entries_completed.min(offer.total_entries),
                offer.total_entries,
                bytes_received.saturating_sub(resumed_bytes),
                started,
            );

            if let Some(st) = storage_opt.take() {
                let ack = st.commit()?;
                with_timeout(
                    CONTROL_IO_TIMEOUT,
                    "sending SessionCommitAck",
                    primary.send_control(&WireFrame::SessionCommitAck(ack.clone())),
                )
                .await?;
                emit_progress(
                    &progress_tx,
                    offer.transfer_id,
                    TransferPhase::Committing,
                    offer.total_bytes,
                    offer.total_bytes,
                    offer.total_entries,
                    offer.total_entries,
                    bytes_received.saturating_sub(resumed_bytes),
                    started,
                );
                return Ok(ReceiveOutcome::FilesCommitted(ack));
            } else {
                let ack = SessionCommitAck {
                    transfer_id: offer.transfer_id,
                    committed_entries: 1,
                    rejected_total: 0,
                    rejected: Vec::new(),
                };
                with_timeout(
                    CONTROL_IO_TIMEOUT,
                    "sending SessionCommitAck",
                    primary.send_control(&WireFrame::SessionCommitAck(ack)),
                )
                .await?;
                return Ok(ReceiveOutcome::TextReceived {
                    transfer_id: offer.transfer_id,
                    kind: offer.kind,
                    text: received_text,
                });
            }
        }

        tokio::select! {
            biased;
            ev_opt = data_rx.recv() => {
                match ev_opt {
                    Some(IncomingDataEvent::Unit(unit)) => {
                        stall_sleep
                            .as_mut()
                            .reset(tokio::time::Instant::now() + TRANSFER_STALL_TIMEOUT);
                        match unit {
                            IncomingDataUnit::Arena { header, payload } => {
                                let actual_hash = *blake3::hash(&payload).as_bytes();
                                let verified = actual_hash == header.batch_hash;
                                if verified {
                                    if is_text {
                                        if let Some(first) = header.entries.first() {
                                            let s = first.offset as usize;
                                            let e = s + first.len as usize;
                                            if e <= payload.len() {
                                                received_text = String::from_utf8_lossy(&payload[s..e]).into_owned();
                                            }
                                        }
                                    } else if let Some(ref mut st) = storage_opt {
                                        let slices: Vec<(u32, &[u8])> = header.entries.iter().map(|e| {
                                            let s = e.offset as usize;
                                            let end = s + e.len as usize;
                                            (e.file_index, &payload[s..end])
                                        }).collect();
                                        st.write_verified_arena(&slices)?;
                                    }
                                    bytes_received += payload.len() as u64;
                                    entries_completed += header.entries.len() as u64;
                                    emit_progress(
                                        &progress_tx,
                                        offer.transfer_id,
                                        TransferPhase::Transferring,
                                        bytes_received,
                                        offer.total_bytes,
                                        entries_completed,
                                        offer.total_entries,
                                        bytes_received.saturating_sub(resumed_bytes),
                                        started,
                                    );
                                }
                                with_timeout(
                                    CONTROL_IO_TIMEOUT,
                                    "sending ArenaAck",
                                    primary.send_control(&WireFrame::ArenaAck(ArenaAck {
                                        transfer_id: offer.transfer_id,
                                        arena_seq: header.arena_seq,
                                        verified,
                                    })),
                                )
                                .await?;
                            }
                            IncomingDataUnit::Chunk { header, payload } => {
                                let actual_hash = *blake3::hash(&payload).as_bytes();
                                let verified = actual_hash == header.chunk_hash;
                                if verified {
                                    if let Some(ref mut st) = storage_opt {
                                        st.write_verified_chunk(
                                            header.file_index,
                                            header.chunk_index,
                                            header.chunk_hash,
                                            &payload,
                                        )?;
                                    }
                                    let key = ChunkKey {
                                        file_index: header.file_index,
                                        chunk_index: header.chunk_index,
                                    };
                                    if received_chunk_keys.insert(key) {
                                        bytes_received += payload.len() as u64;
                                        if let Some(rem) = large_chunks_remaining.get_mut(&header.file_index) {
                                            *rem = rem.saturating_sub(1);
                                            if *rem == 0 {
                                                entries_completed += 1;
                                            }
                                        }
                                        emit_progress(
                                            &progress_tx,
                                            offer.transfer_id,
                                            TransferPhase::Transferring,
                                            bytes_received,
                                            offer.total_bytes,
                                            entries_completed,
                                            offer.total_entries,
                                            bytes_received.saturating_sub(resumed_bytes),
                                            started,
                                        );
                                    }
                                }
                                with_timeout(
                                    CONTROL_IO_TIMEOUT,
                                    "sending ChunkAck",
                                    primary.send_control(&WireFrame::ChunkAck(ChunkAck {
                                        transfer_id: offer.transfer_id,
                                        file_index: header.file_index,
                                        chunk_index: header.chunk_index,
                                        verified,
                                    })),
                                )
                                .await?;
                            }
                        }
                    }
                    Some(IncomingDataEvent::StreamError(msg)) => {
                        if !commit_requested {
                            return Err(TransportError::Io(std::io::Error::new(
                                std::io::ErrorKind::BrokenPipe,
                                format!("incoming data stream interrupted: {msg}"),
                            )));
                        }
                    }
                    None => {
                        if !commit_requested {
                            return Err(TransportError::Proto(
                                nearlane_proto::ProtoError::UnexpectedEof,
                            ));
                        }
                    }
                }
            }
            ctrl_frame = primary.recv_control(), if !commit_requested => {
                stall_sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + TRANSFER_STALL_TIMEOUT);
                match ctrl_frame? {
                    Some(WireFrame::FileSeal(seal)) => {
                        pending_seals.insert(seal.file_index, seal);
                    }
                    Some(WireFrame::SessionCommit(_)) => {
                        commit_requested = true;
                    }
                    Some(WireFrame::Cancel(Cancel { reason, .. })) => {
                        if reason == nearlane_proto::cancel_reason::USER_CANCELLED {
                            if let Some(st) = storage_opt.take() {
                                let _ = st.discard_on_user_cancel();
                            }
                        }
                        return Err(TransportError::Cancelled { reason });
                    }
                    Some(WireFrame::Error(e)) => {
                        return Err(TransportError::RemoteError { code: e.code, detail: e.detail });
                    }
                    Some(WireFrame::PathDown(_)) | Some(WireFrame::Heartbeat(_)) => {}
                    _ => {
                        return Err(TransportError::Proto(nearlane_proto::ProtoError::UnexpectedEof));
                    }
                }
            }
            () = &mut stall_sleep, if !commit_requested => {
                return Err(TransportError::Timeout(format!(
                    "no transfer data received from sender for {}s",
                    TRANSFER_STALL_TIMEOUT.as_secs()
                )));
            }
        }
    }
}

enum IncomingDataEvent {
    Unit(IncomingDataUnit),
    StreamError(String),
}

enum IncomingDataUnit {
    Arena { header: ArenaHeader, payload: Vec<u8> },
    Chunk { header: ChunkHeader, payload: Vec<u8> },
}

async fn read_incoming_data_stream(
    uni: &mut quinn::RecvStream,
) -> Result<Option<IncomingDataUnit>, TransportError> {
    let mut tag = [0u8; 1];
    uni.read_exact(&mut tag).await?;
    match tag[0] {
        stream_tag::ARENA => {
            let Some(raw) =
                nearlane_proto::read_envelope_async(uni, MAX_BULK_FRAME_BYTES).await?
            else {
                return Ok(None);
            };
            let WireFrame::ArenaHeader(header) = WireFrame::decode(raw)? else {
                return Ok(None);
            };
            let mut payload = vec![0u8; header.payload_bytes as usize];
            uni.read_exact(&mut payload).await?;
            Ok(Some(IncomingDataUnit::Arena { header, payload }))
        }
        stream_tag::CHUNK => {
            let Some(raw) =
                nearlane_proto::read_envelope_async(uni, MAX_CONTROL_FRAME_BYTES).await?
            else {
                return Ok(None);
            };
            let WireFrame::ChunkHeader(header) = WireFrame::decode(raw)? else {
                return Ok(None);
            };
            let mut payload = vec![0u8; header.chunk_len as usize];
            uni.read_exact(&mut payload).await?;
            Ok(Some(IncomingDataUnit::Chunk { header, payload }))
        }
        _ => Ok(None),
    }
}

fn build_resume_state_page(
    transfer_id: [u8; 16],
    journal: &nearlane_storage::StagingJournal,
) -> ResumeStatePage {
    let max_small = journal.completed_small_files.iter().copied().max();
    let mut small_bitmap = match max_small {
        Some(m) => vec![0u8; (m as usize / 8) + 1],
        None => Vec::new(),
    };
    for &idx in &journal.completed_small_files {
        small_bitmap[(idx / 8) as usize] |= 1 << (idx % 8);
    }

    let mut large_files = Vec::new();
    for (&fidx, chunks) in &journal.completed_chunks {
        let Some(&max_c) = chunks.keys().max() else {
            continue;
        };
        let mut bm = vec![0u8; (max_c as usize / 8) + 1];
        for &cidx in chunks.keys() {
            bm[(cidx / 8) as usize] |= 1 << (cidx % 8);
        }
        large_files.push(nearlane_proto::LargeFileBitmap {
            file_index: fidx,
            chunk_bitmap: bm,
        });
    }

    ResumeStatePage {
        transfer_id,
        page_seq: 0,
        is_last: true,
        small_file_bitmap_offset: 0,
        small_file_bitmap: small_bitmap,
        large_files,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use super::*;
    use crate::endpoint::{EndpointTuning, create_client_endpoint, create_server_endpoint};
    use nearlane_identity::{KeyStorageKind, SoftwareIdentityKey, TrustPolicy};
    use tempfile::TempDir;

    #[tokio::test]
    async fn end_to_end_quic_small_and_large_file_transfer() {
        let tmp = TempDir::new().unwrap();
        let src_dir = tmp.path().join("src");
        let dst_dir = tmp.path().join("dst");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        // Small files (<512 KiB -> Arena) + 1 Large file (5 MiB -> 2 chunks)
        fs::write(src_dir.join("hello.txt"), b"hello nearlane").unwrap();
        fs::write(src_dir.join("sub/note.md"), b"# Nested file").unwrap();
        let large_data: Vec<u8> = (0..(5 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        fs::write(src_dir.join("big.bin"), &large_data).unwrap();

        let srv_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let cli_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let tuning = EndpointTuning::default();

        let server = create_server_endpoint(
            "127.0.0.1:0".parse().unwrap(),
            srv_key.clone(),
            "Receiver",
            TrustPolicy::PinExact(cli_key.spki_hash()),
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();
        let srv_addr = server.local_addr().unwrap();

        let client = create_client_endpoint(
            Some("127.0.0.1:0".parse().unwrap()),
            cli_key.clone(),
            "Sender",
            TrustPolicy::PinExact(srv_key.spki_hash()),
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();

        let dst_clone = dst_dir.clone();
        let srv_task = tokio::spawn(async move {
            let incoming = server.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let (link, _) = MultiPathLink::accept_primary(
                conn,
                "Receiver".into(),
                nearlane_proto::caps::DEFAULT_V1,
                "lo".into(),
            )
            .await
            .unwrap();
            let WireFrame::SessionOffer(offer) =
                link.primary_path().unwrap().recv_control().await.unwrap().unwrap()
            else {
                panic!("expected offer");
            };
            let outcome = receive_transfer_session(
                &link,
                offer,
                OfferDecision::Accept {
                    dest_root: dst_clone,
                    private_staging_base: None,
                    target_mode: StorageTargetMode::NativeAtomic,
                    conflict_policy: ConflictPolicy::AutoRename,
                    security_policy: SecurityMetadataPolicy::fleet_default(),
                    space_reserve_bytes: 0,
                },
                None,
            )
            .await
            .unwrap();
            // Keep link alive until sender finishes reading SessionCommitAck and closes
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                link.primary_path().unwrap().connection.closed(),
            )
            .await;
            outcome
        });

        let conn = client.connect(srv_addr, "nearlane.local").unwrap().await.unwrap();
        let link = MultiPathLink::initiate_primary(
            conn,
            "Sender".into(),
            nearlane_proto::caps::DEFAULT_V1,
            "lo".into(),
        )
        .await
        .unwrap();

        let tid = [0x99u8; 16];
        let prepared = prepare_files_for_send(tid, &[src_dir.clone()], false, None).unwrap();
        let (ptx, mut prx) = mpsc::unbounded_channel();
        let send_res = send_transfer_session(&link, &prepared, Some(ptx)).await.unwrap();
        link.close_all(b"done");
        let recv_res = srv_task.await.unwrap();

        let mut progress_events = Vec::new();
        while let Ok(ev) = prx.try_recv() {
            progress_events.push(ev);
        }
        assert!(
            progress_events.iter().any(|e| e.bytes_transferred == prepared.total_bytes),
            "sender must emit progress up to 100%"
        );

        assert_eq!(send_res.ack.committed_entries, 5); // src, sub, hello.txt, note.md, big.bin
        assert!(matches!(recv_res, ReceiveOutcome::FilesCommitted(_)));
        assert_eq!(fs::read(dst_dir.join("src/hello.txt")).unwrap(), b"hello nearlane");
        assert_eq!(fs::read(dst_dir.join("src/sub/note.md")).unwrap(), b"# Nested file");
        assert_eq!(fs::read(dst_dir.join("src/big.bin")).unwrap(), large_data);
    }

    #[tokio::test]
    async fn receiver_storage_error_notifies_sender_promptly() {
        let tmp = TempDir::new().unwrap();
        let src_file = tmp.path().join("sample.bin");
        let data: Vec<u8> = vec![0x42u8; 5 * 1024 * 1024];
        fs::write(&src_file, &data).unwrap();
        // Use a regular file path as dest_root so ReceiveStorageSession::open_or_resume fails with Io error!
        let bad_dest = tmp.path().join("not-a-dir");
        fs::write(&bad_dest, b"file").unwrap();

        let srv_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let cli_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let tuning = EndpointTuning::default();

        let server = create_server_endpoint(
            "127.0.0.1:0".parse().unwrap(),
            srv_key.clone(),
            "Receiver",
            TrustPolicy::PinExact(cli_key.spki_hash()),
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();
        let srv_addr = server.local_addr().unwrap();

        let client = create_client_endpoint(
            Some("127.0.0.1:0".parse().unwrap()),
            cli_key.clone(),
            "Sender",
            TrustPolicy::PinExact(srv_key.spki_hash()),
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();

        let srv_task = tokio::spawn(async move {
            let incoming = server.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let (link, _) = MultiPathLink::accept_primary(
                conn,
                "Receiver".into(),
                nearlane_proto::caps::DEFAULT_V1,
                "lo".into(),
            )
            .await
            .unwrap();
            let WireFrame::SessionOffer(offer) =
                link.primary_path().unwrap().recv_control().await.unwrap().unwrap()
            else {
                panic!("expected offer");
            };
            let res = receive_transfer_session(
                &link,
                offer,
                OfferDecision::Accept {
                    dest_root: bad_dest,
                    private_staging_base: None,
                    target_mode: StorageTargetMode::NativeAtomic,
                    conflict_policy: ConflictPolicy::AutoRename,
                    security_policy: SecurityMetadataPolicy::fleet_default(),
                    space_reserve_bytes: 0,
                },
                None,
            )
            .await;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                link.primary_path().unwrap().connection.closed(),
            )
            .await;
            res
        });

        let conn = client.connect(srv_addr, "nearlane.local").unwrap().await.unwrap();
        let link = MultiPathLink::initiate_primary(
            conn,
            "Sender".into(),
            nearlane_proto::caps::DEFAULT_V1,
            "lo".into(),
        )
        .await
        .unwrap();

        let prepared = prepare_files_for_send([0x77u8; 16], &[src_file], false, None).unwrap();
        let send_res = tokio::time::timeout(
            Duration::from_secs(5),
            send_transfer_session(&link, &prepared, None),
        )
        .await
        .expect("sender must NOT hang when receiver fails");
        link.close_all(b"err");

        assert!(
            matches!(send_res, Err(TransportError::RemoteError { code: error_code::STORAGE_FAILED, .. })),
            "expected RemoteError(STORAGE_FAILED), got {send_res:?}"
        );
        let recv_res = srv_task.await.unwrap();
        assert!(recv_res.is_err());
    }
}
