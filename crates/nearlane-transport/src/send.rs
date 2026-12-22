//! The sending side of a transfer.
//!
//! Work is cut into units of up to 4 MiB: many small files packed together, or one chunk of a
//! large file. Several units are in flight at once, each on its own stream, and every
//! acknowledgement immediately makes room for the next one.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use nearlane_proto::{
    ARENA_MAX_PAYLOAD, ArenaEntry, ArenaHeader, ChunkHeader, FileSeal, MAX_BULK_FRAME_BYTES, ResumeStatePage,
    SessionCommit, SessionCommitAck, WireFrame, chunk_count, chunk_len, compute_hashlist_root, entry_kind, error_code,
    read_envelope, stream_tag, verdict_code,
};
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::progress::{Activity, Reporter};
use crate::{
    CancelSignal, HEARTBEAT, OutgoingTransfer, PeerLink, Phase, Result, TransferProgress, TransportError, blocking,
    explained, heartbeat, unexpected, within,
};

/// Units being read, sent or awaiting acknowledgement at once.
const WINDOW: usize = 8;
/// However tiny the files are. Nobody sees any progress until all files of an arena are stored.
const MAX_ARENA_FILES: usize = 1024;
/// A person has 60 seconds to answer; allow for the round trip.
const VERDICT_TIMEOUT: Duration = Duration::from_secs(75);
/// No sign of life for this long: neither bytes nor receipts nor heartbeats. Receivers up to 0.1.4
/// send none of the latter.
const STALL_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// Verifying resumed data and flushing to disk take as long as they take, and newer receivers send
/// heartbeats meanwhile. This bounds the silence of others.
const DISK_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_RETRIES: u32 = 5;
/// Granularity at which a write counts as activity.
const WRITE_STEP: usize = 256 * 1024;

/// Offer `transfer` to the peer and, if accepted, send it.
///
/// Returns once the peer has stored everything durably.
pub async fn send_transfer(
    link: &PeerLink,
    transfer: Arc<OutgoingTransfer>,
    progress: &watch::Sender<TransferProgress>,
    cancel: &CancelSignal,
) -> Result<SessionCommitAck> {
    let id = transfer.id();
    let result = tokio::select! {
        result = async {
            match run(link, transfer, progress).await {
                Err(err) => Err(explained(link, err).await),
                done => done,
            }
        } => result,
        reason = cancel.cancelled() => Err(TransportError::Cancelled { reason, by_peer: false }),
    };
    if let Some(notice) = result.as_ref().err().and_then(|err| err.notice(id)) {
        let _ = link.send(&notice);
    }
    result
}

async fn run(
    link: &PeerLink,
    transfer: Arc<OutgoingTransfer>,
    progress: &watch::Sender<TransferProgress>,
) -> Result<SessionCommitAck> {
    let mut report = Reporter::new(progress, transfer.total_bytes(), transfer.total_entries());

    let prepared = Arc::clone(&transfer);
    link.send_offer(blocking(move || prepared.offer()).await??)?;
    match within(VERDICT_TIMEOUT, link.recv()).await? {
        WireFrame::SessionVerdict(v) if v.code == verdict_code::ACCEPTED => {}
        WireFrame::SessionVerdict(v) => {
            return Err(TransportError::Declined { code: v.code, missing_bytes: v.missing_bytes });
        }
        other => return Err(unexpected(other)),
    }
    report.update(Phase::Transferring, 0, 0);

    let peer_has = {
        let mut exchange = std::pin::pin!(async {
            send_manifest(link.connection(), &transfer).await?;
            read_resume_state(link.connection(), &transfer).await
        });
        loop {
            tokio::select! {
                peer_has = &mut exchange => break peer_has?,
                frame = within(DISK_TIMEOUT, link.recv()) => match frame? {
                    WireFrame::Heartbeat(_) => {}
                    other => return Err(unexpected(other)),
                },
            }
        }
    };

    let hashes = send_units(link, &transfer, &peer_has, &mut report).await?;
    for (file_index, chunk_hashes) in hashes {
        link.send(&WireFrame::FileSeal(FileSeal {
            transfer_id: transfer.id(),
            file_index,
            chunk_count: chunk_hashes.len() as u32,
            hashlist_root: compute_hashlist_root(&chunk_hashes),
        }))?;
    }
    link.send(&WireFrame::SessionCommit(SessionCommit { transfer_id: transfer.id() }))?;
    report.update(Phase::Finishing, transfer.total_bytes(), transfer.total_entries());

    loop {
        match within(DISK_TIMEOUT, link.recv()).await? {
            WireFrame::SessionCommitAck(ack) => return Ok(ack),
            WireFrame::Heartbeat(_) => {}
            // Receivers up to 0.1.4 ask for the hash list, then store the damaged file anyway.
            WireFrame::HashListRequest(_) => {
                let detail = "a file failed its final check".into();
                return Err(TransportError::Remote { code: error_code::HASH_MISMATCH, detail });
            }
            other => return Err(unexpected(other)),
        }
    }
}

async fn send_manifest(connection: &quinn::Connection, transfer: &OutgoingTransfer) -> Result<()> {
    let mut stream = connection.open_uni().await?;
    stream.write_all(&[stream_tag::MANIFEST]).await?;
    for page in transfer.manifest_pages() {
        stream.write_all(&page?).await?;
    }
    stream.finish()?;
    Ok(())
}

/// What an earlier attempt already delivered.
#[derive(Default)]
struct PeerHas {
    small: Vec<u8>,
    chunks: HashMap<u32, Vec<u8>>,
}

impl PeerHas {
    /// Whatever the peer claims beyond what there is would only fill our memory.
    fn add(&mut self, page: ResumeStatePage, transfer: &OutgoingTransfer) {
        // Pages arrive in order and start on a byte boundary. Anything else is resent, not trusted.
        if page.small_file_bitmap_offset as usize == self.small.len() * 8 {
            self.small.extend(page.small_file_bitmap);
            self.small.truncate(transfer.total_entries().div_ceil(8) as usize);
        }
        for mut file in page.large_files {
            let entry = transfer.entry(file.file_index).filter(|entry| entry.kind == entry_kind::LARGE_FILE);
            if let Some(entry) = entry {
                file.chunk_bitmap.truncate(chunk_count(entry.size).div_ceil(8) as usize);
                file.chunk_bitmap.shrink_to_fit();
                self.chunks.insert(file.file_index, file.chunk_bitmap);
            }
        }
    }
}

fn bit(bits: &[u8], index: u32) -> bool {
    bits.get(index as usize / 8).is_some_and(|byte| byte & (1 << (index % 8)) != 0)
}

async fn read_resume_state(connection: &quinn::Connection, transfer: &OutgoingTransfer) -> Result<PeerHas> {
    let mut stream = connection.accept_uni().await?;
    let mut tag = [0];
    stream.read_exact(&mut tag).await?;
    if tag != [stream_tag::RESUME_STATE] {
        return Err(TransportError::Protocol(format!("expected resume state, got stream {tag:?}")));
    }
    let mut state = PeerHas::default();
    while let Some(raw) = read_envelope(&mut stream, MAX_BULK_FRAME_BYTES).await? {
        let WireFrame::ResumeStatePage(page) = WireFrame::decode(raw)? else { continue };
        let is_last = page.is_last;
        state.add(page, transfer);
        if is_last {
            break;
        }
    }
    Ok(state)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Unit {
    Arena {
        seq: u32,
        files: Vec<u32>,
    },
    Chunk {
        file: u32,
        chunk: u32,
    },
    /// The peer has this chunk. Its hash is still needed to vouch for the whole file.
    HashOnly {
        file: u32,
        chunk: u32,
    },
}

#[derive(Debug, PartialEq, Eq, Hash)]
enum UnitKey {
    Arena(u32),
    Chunk(u32, u32),
}

/// Cut everything the peer is missing into units.
fn plan(transfer: &OutgoingTransfer, peer_has: &PeerHas) -> VecDeque<Unit> {
    let mut units = VecDeque::new();
    let mut chunks = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0;
    let mut seq = 0;
    let mut flush = |files: &mut Vec<u32>| {
        units.push_back(Unit::Arena { seq, files: std::mem::take(files) });
        seq += 1;
    };
    for entry in transfer.entries() {
        let file = entry.index;
        if entry.kind == entry_kind::SMALL_FILE && !bit(&peer_has.small, file) {
            if !files.is_empty()
                && (files.len() == MAX_ARENA_FILES || bytes + entry.size > u64::from(ARENA_MAX_PAYLOAD))
            {
                flush(&mut files);
                bytes = 0;
            }
            files.push(file);
            bytes += entry.size;
        } else if entry.kind == entry_kind::LARGE_FILE {
            let done = peer_has.chunks.get(&file).map_or(&[][..], Vec::as_slice);
            chunks.extend((0..chunk_count(entry.size)).map(|chunk| {
                if bit(done, chunk) { Unit::HashOnly { file, chunk } } else { Unit::Chunk { file, chunk } }
            }));
        }
    }
    if !files.is_empty() {
        flush(&mut files);
    }
    units.extend(chunks);
    units
}

/// Counts what the peer has confirmed.
struct Delivered<'a> {
    transfer: &'a OutgoingTransfer,
    sizes: HashMap<u32, (u64, u32)>,
    bytes: u64,
    entries: u64,
}

impl<'a> Delivered<'a> {
    fn new(transfer: &'a OutgoingTransfer, peer_has: &PeerHas) -> Self {
        let mut this = Self { transfer, sizes: HashMap::new(), bytes: 0, entries: 0 };
        for entry in transfer.entries() {
            match entry.kind {
                entry_kind::LARGE_FILE => {
                    this.sizes.insert(entry.index, (entry.size, chunk_count(entry.size)));
                }
                entry_kind::SMALL_FILE if !bit(&peer_has.small, entry.index) => {}
                _ => {
                    this.entries += 1;
                    this.bytes += entry.size;
                }
            }
        }
        this
    }

    fn add(&mut self, unit: &Unit) {
        match unit {
            Unit::Arena { files, .. } => {
                self.entries += files.len() as u64;
                self.bytes += self.transfer.small_bytes(files);
            }
            Unit::Chunk { file, chunk } | Unit::HashOnly { file, chunk } => {
                let (size, remaining) = self.sizes.get_mut(file).expect("planned from the same entries");
                self.bytes += chunk_len(*size, *chunk);
                *remaining -= 1;
                self.entries += u64::from(*remaining == 0);
            }
        }
    }
}

impl OutgoingTransfer {
    fn small_bytes(&self, files: &[u32]) -> u64 {
        // Indices ascend, so one forward pass finds them all.
        let mut wanted = files.iter().peekable();
        let Some(first) = files.first() else { return 0 };
        self.entries()
            .skip(*first as usize)
            .take_while(|entry| entry.index <= *files.last().expect("not empty"))
            .filter(|entry| wanted.next_if(|index| **index == entry.index).is_some())
            .map(|entry| entry.size)
            .sum()
    }
}

/// Send every missing unit. Returns the chunk hashes of each large file.
async fn send_units(
    link: &PeerLink,
    transfer: &Arc<OutgoingTransfer>,
    peer_has: &PeerHas,
    report: &mut Reporter<'_>,
) -> Result<HashMap<u32, Vec<[u8; 32]>>> {
    let mut queue = plan(transfer, peer_has);
    let mut hashes: HashMap<u32, Vec<[u8; 32]>> = transfer
        .entries()
        .filter(|entry| entry.kind == entry_kind::LARGE_FILE)
        .map(|entry| (entry.index, vec![[0; 32]; chunk_count(entry.size) as usize]))
        .collect();
    let mut delivered = Delivered::new(transfer, peer_has);
    let mut tasks = JoinSet::new();
    let mut unacknowledged: HashMap<UnitKey, Unit> = HashMap::new();
    let mut hashing = 0;
    let mut retries = 0;
    let mut started = 0;
    let activity = Activity::new();
    let mut heartbeats = tokio::time::interval(HEARTBEAT);
    heartbeats.reset();

    report.update(Phase::Transferring, delivered.bytes, delivered.entries);
    loop {
        while unacknowledged.len() + hashing < WINDOW {
            let Some(unit) = queue.pop_front() else { break };
            match &unit {
                Unit::Arena { seq, .. } => _ = unacknowledged.insert(UnitKey::Arena(*seq), unit.clone()),
                Unit::Chunk { file, chunk } => {
                    unacknowledged.insert(UnitKey::Chunk(*file, *chunk), unit.clone());
                }
                Unit::HashOnly { .. } => hashing += 1,
            }
            // Earlier units go first, so acknowledgements arrive steadily instead of all at once.
            started -= 1;
            let (connection, transfer) = (link.connection().clone(), Arc::clone(transfer));
            tasks.spawn(send_unit(connection, transfer, unit, started, activity.clone()));
        }
        if unacknowledged.is_empty() && tasks.is_empty() {
            return Ok(hashes);
        }
        let acknowledged = tokio::select! {
            Some(sent) = tasks.join_next() => {
                let (unit, hash) = sent.map_err(|err| TransportError::Io(std::io::Error::other(err)))??;
                if let Unit::Chunk { file, chunk } | Unit::HashOnly { file, chunk } = unit {
                    hashes.get_mut(&file).expect("planned from the same entries")[chunk as usize] = hash;
                }
                if !matches!(unit, Unit::HashOnly { .. }) {
                    continue;
                }
                hashing -= 1;
                activity.touch();
                Some(unit)
            }
            frame = link.recv() => {
                let (key, verified) = match frame? {
                    WireFrame::ArenaAck(ack) => (UnitKey::Arena(ack.arena_seq), ack.verified),
                    WireFrame::ChunkAck(ack) => {
                        (UnitKey::Chunk(ack.file_index, ack.chunk_index), ack.verified)
                    }
                    // Still busy with what it has. Its disk can take minutes to create many files.
                    WireFrame::Heartbeat(_) => {
                        activity.touch();
                        continue;
                    }
                    other => return Err(unexpected(other)),
                };
                activity.touch();
                match unacknowledged.remove(&key) {
                    Some(unit) if verified => Some(unit),
                    Some(_) if retries == MAX_RETRIES => {
                        let detail = "data keeps arriving damaged".into();
                        return Err(TransportError::Remote { code: error_code::HASH_MISMATCH, detail });
                    }
                    Some(unit) => {
                        retries += 1;
                        queue.push_front(unit);
                        None
                    }
                    None => return Err(TransportError::Protocol(format!("unexpected receipt for {key:?}"))),
                }
            }
            _ = heartbeats.tick() => {
                link.send(&heartbeat())?;
                None
            }
            () = activity.idle_for(STALL_TIMEOUT) => {
                return Err(TransportError::Stalled(STALL_TIMEOUT.as_secs()));
            }
        };
        if let Some(unit) = acknowledged {
            delivered.add(&unit);
            report.update(Phase::Transferring, delivered.bytes, delivered.entries);
        }
    }
}

async fn send_unit(
    connection: quinn::Connection,
    transfer: Arc<OutgoingTransfer>,
    unit: Unit,
    priority: i32,
    activity: Activity,
) -> Result<(Unit, [u8; 32])> {
    let (unit, header, payload, hash) = blocking(move || load(&transfer, unit)).await??;
    let Some((tag, header)) = header else { return Ok((unit, hash)) };
    let mut stream = connection.open_uni().await?;
    let _ = stream.set_priority(priority);
    stream.write_all(&[tag]).await?;
    stream.write_all(&header.encode()?).await?;
    let mut rest = Bytes::from(payload);
    while !rest.is_empty() {
        stream.write_chunk(rest.split_to(rest.len().min(WRITE_STEP))).await?;
        activity.touch();
    }
    stream.finish()?;
    Ok((unit, hash))
}

type Loaded = (Unit, Option<(u8, WireFrame)>, Vec<u8>, [u8; 32]);

/// Read a unit from disk and hash it.
fn load(transfer: &OutgoingTransfer, unit: Unit) -> Result<Loaded> {
    let transfer_id = transfer.id();
    match unit {
        Unit::Arena { seq, ref files } => {
            let mut payload = Vec::with_capacity(transfer.small_bytes(files) as usize);
            let mut entries = Vec::with_capacity(files.len());
            for &file_index in files {
                let offset = payload.len() as u32;
                transfer.read_small(file_index, &mut payload)?;
                entries.push(ArenaEntry { file_index, offset, len: payload.len() as u32 - offset });
            }
            let hash = *blake3::hash(&payload).as_bytes();
            let header = WireFrame::ArenaHeader(ArenaHeader {
                transfer_id,
                arena_seq: seq,
                payload_bytes: payload.len() as u32,
                batch_hash: hash,
                entries,
            });
            Ok((unit, Some((stream_tag::ARENA, header)), payload, hash))
        }
        Unit::Chunk { file, chunk } | Unit::HashOnly { file, chunk } => {
            let payload = transfer.read_chunk(file, chunk)?;
            let hash = *blake3::hash(&payload).as_bytes();
            if matches!(unit, Unit::HashOnly { .. }) {
                return Ok((unit, None, Vec::new(), hash));
            }
            let header = WireFrame::ChunkHeader(ChunkHeader {
                transfer_id,
                file_index: file,
                chunk_index: chunk,
                chunk_len: payload.len() as u32,
                chunk_hash: hash,
            });
            Ok((unit, Some((stream_tag::CHUNK, header)), payload, hash))
        }
    }
}

#[cfg(test)]
mod tests {
    use nearlane_identity::{DeviceKey, TrustPolicy};
    use nearlane_proto::{ALPN_TRANSFER, ArenaAck, LargeFileBitmap, SessionVerdict};

    use super::*;
    use crate::{Endpoint, cancellation};

    /// Creating a thousand files can take a minute, on a memory card for example.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_receiver_may_take_long_as_long_as_it_says_so() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("a");
        std::fs::write(&file, "x").unwrap();
        let (a_key, b_key) = (DeviceKey::generate(), DeviceKey::generate());
        let [a, b] = [&a_key, &b_key].map(|key| Endpoint::bind("127.0.0.1:0".parse().unwrap(), key, "x").unwrap());
        for says_so in [true, false] {
            let pin = TrustPolicy::PinExact(b_key.spki_hash());
            let send = async {
                let connection = a.connect(b.local_addr().unwrap(), &a_key, "a", pin, ALPN_TRANSFER).await.unwrap();
                let link = PeerLink::initiate(connection, "a").await.unwrap();
                let transfer = OutgoingTransfer::files([1; 16], std::slice::from_ref(&file), false).unwrap();
                send_transfer(&link, Arc::new(transfer), &watch::Sender::default(), &cancellation().1).await
            };
            let receive = async {
                let link = PeerLink::accept(b.accept().await.unwrap().await.unwrap(), "b").await.unwrap();
                let _offer = link.recv().await.unwrap();
                let transfer_id = [1; 16];
                let accepted = SessionVerdict { transfer_id, code: verdict_code::ACCEPTED, missing_bytes: 0 };
                link.send(&WireFrame::SessionVerdict(accepted)).unwrap();
                let mut nothing_yet = link.connection().open_uni().await.unwrap();
                let page = ResumeStatePage {
                    transfer_id,
                    page_seq: 0,
                    is_last: true,
                    small_file_bitmap_offset: 0,
                    small_file_bitmap: vec![0],
                    large_files: vec![],
                };
                nothing_yet.write_all(&[stream_tag::RESUME_STATE]).await.unwrap();
                nothing_yet.write_all(&WireFrame::ResumeStatePage(page).encode().unwrap()).await.unwrap();
                for _ in 0..12 {
                    tokio::time::sleep(STALL_TIMEOUT / 5).await;
                    if says_so {
                        let _ = link.send(&heartbeat());
                    }
                }
                let _ = link.send(&WireFrame::ArenaAck(ArenaAck { transfer_id, arena_seq: 0, verified: true }));
                let ack = SessionCommitAck { transfer_id, committed_entries: 1, rejected_total: 0, rejected: vec![] };
                let _ = link.send(&WireFrame::SessionCommitAck(ack));
                link
            };
            let (sent, _link) = tokio::join!(send, receive);
            match says_so {
                true => assert_eq!(sent.unwrap().committed_entries, 1),
                false => assert!(matches!(sent, Err(TransportError::Stalled(_))), "{sent:?}"),
            }
        }
    }

    #[test]
    fn a_receiver_cannot_fill_our_memory_with_what_it_claims_to_have() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (small, large) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::write(&small, "x").unwrap();
        std::fs::File::create(&large).unwrap().set_len(1 << 20).unwrap();
        let transfer = OutgoingTransfer::files([1; 16], &[small, large], false).unwrap();
        let mut peer = PeerHas::default();
        for page in 0..100 {
            let file = |index| LargeFileBitmap { file_index: index, chunk_bitmap: vec![0xff; 1000] };
            peer.add(
                ResumeStatePage {
                    transfer_id: [1; 16],
                    page_seq: page,
                    is_last: false,
                    small_file_bitmap_offset: peer.small.len() as u32 * 8,
                    small_file_bitmap: vec![0xff; 1000],
                    large_files: vec![file(0), file(1), file(page + 2)],
                },
                &transfer,
            );
        }
        assert_eq!((peer.small.len(), peer.chunks.len(), peer.chunks[&1].len()), (1, 1, 1));
    }
}
