//! The receiving side of a transfer.

use std::convert::Infallible;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use nearlane_proto::{
    ARENA_MAX_PAYLOAD, ArenaAck, CHUNK_SIZE, ChunkAck, FileSeal, LargeFileBitmap, MAX_BULK_FRAME_BYTES,
    MAX_TOP_LEVEL_NAMES, ManifestEntry, ManifestHasher, ResumeStatePage, SessionCommitAck, SessionOffer,
    SessionVerdict, WireFrame, chunk_count, encode_raw_envelope, entry_kind, read_envelope, stream_tag, transfer_kind,
    verdict_code,
};
use nearlane_storage::{
    Announced, CommitReport, ManifestBuilder, Opened, ReceiveOptions, StagingSession, StorageError,
};
use parking_lot::Mutex;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::link::ControlSender;
use crate::progress::{Activity, Reporter};
use crate::{
    CancelSignal, HEARTBEAT, PeerLink, Phase, Result, TransferProgress, TransportError, blocking, explained, heartbeat,
    unexpected, within,
};

/// Units held in memory at once, each up to 4 MiB, whatever the peer tries to push.
const MAX_UNITS: usize = 8;
/// Nothing received for this long, not even a heartbeat.
const STALL_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_RESUME_PAGE_BYTES: usize = 512 * 1024;

/// Where an accepted transfer goes.
pub enum Destination {
    /// Into a folder. `staging_key` must be unique to this sender and transfer.
    Folder { staging_key: [u8; 16], options: ReceiveOptions },
    /// Into memory, for messages.
    Text,
    /// Nowhere: this transfer was stored before, but the sender never learned of it.
    AlreadyStored(CommitReport),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    Files(CommitReport),
    /// All of it had arrived before, but was not in its place yet. Now it is. The sender does not
    /// know yet: tell it with [`Destination::AlreadyStored`].
    Before(CommitReport),
    Text(String),
}

/// Turn an offer down.
pub fn reject_offer(link: &PeerLink, offer: &SessionOffer, code: u16, missing_bytes: u64) -> Result<()> {
    link.send(&verdict(offer, code, missing_bytes))
}

/// Accept `offer` and receive it.
///
/// If this fails for any reason but the user cancelling, what arrived is kept, and the same
/// transfer resumes when it is offered again.
pub async fn receive_transfer(
    link: &PeerLink,
    offer: &SessionOffer,
    destination: Destination,
    progress: &watch::Sender<TransferProgress>,
    cancel: &CancelSignal,
) -> Result<Received> {
    let mut held = Held::Nothing;
    let result = match run(link, offer, destination, progress, cancel, &mut held).await {
        Err(err) => Err(explained(link, err).await),
        done => done,
    };
    let Err(err) = &result else { return result };
    // First of all, because the sender does not wait long for a reason, and would then try again.
    let notice = match err {
        // Only a verdict can carry this. Versions up to 0.1.4 just fail on one that comes late.
        TransportError::Storage(StorageError::InsufficientSpace { missing_bytes }) => {
            Some(verdict(offer, verdict_code::INSUFFICIENT_SPACE, *missing_bytes))
        }
        err => err.notice(offer.transfer_id),
    };
    if let Some(notice) = notice {
        let _ = link.send(&notice);
    }
    // With another manifest than the one offered, nothing can be resumed either.
    let is_other = matches!(held, Held::Manifest(_)) && matches!(err, TransportError::Protocol(_));
    held.release(err.is_final() || is_other).await;
    result
}

fn verdict(offer: &SessionOffer, code: u16, missing_bytes: u64) -> WireFrame {
    WireFrame::SessionVerdict(SessionVerdict { transfer_id: offer.transfer_id, code, missing_bytes })
}

/// What an unfinished transfer keeps on the disk, and who may be working on it.
enum Held {
    Nothing,
    Manifest(Collector),
    Verification { stop: Arc<AtomicBool>, task: JoinHandle<Result<Sink>> },
    Data(Data),
}

struct Data {
    sink: Arc<Sink>,
    writes: Arc<Semaphore>,
    units: JoinSet<Result<()>>,
}

impl Data {
    /// Writes already handed to the disk cannot be interrupted, only waited for.
    async fn into_sink(mut self) -> Sink {
        self.units.shutdown().await;
        let _all_done = self.writes.acquire_many(MAX_UNITS as u32).await;
        Arc::into_inner(self.sink).expect("no task or write is left to hold it")
    }
}

impl Held {
    /// Wait until nothing works on the files any more, so that another attempt can.
    async fn release(self, discard: bool) {
        let sink = match self {
            Self::Nothing => return,
            Self::Manifest(collector) => {
                if discard {
                    let _ = blocking(move || collector.discard()).await;
                }
                return;
            }
            Self::Verification { stop, task } => {
                stop.store(true, Ordering::Relaxed);
                let Ok(Ok(sink)) = task.await else { return };
                sink
            }
            Self::Data(data) => data.into_sink().await,
        };
        if discard {
            let _ = blocking(move || sink.discard()).await;
        }
    }
}

async fn run(
    link: &PeerLink,
    offer: &SessionOffer,
    destination: Destination,
    progress: &watch::Sender<TransferProgress>,
    cancel: &CancelSignal,
    held: &mut Held,
) -> Result<Received> {
    let mut report = Reporter::new(progress, offer.total_bytes, offer.total_entries);
    let is_text = matches!(offer.kind, transfer_kind::TEXT | transfer_kind::CLIPBOARD);
    if is_text != matches!(destination, Destination::Text) && !matches!(destination, Destination::AlreadyStored(_)) {
        return Err(TransportError::Protocol(format!("transfer kind {} cannot go there", offer.kind)));
    }
    let announced = Announced { entries: offer.total_entries, bytes: offer.total_bytes };
    let manifest_root = offer.manifest_root;
    let collector = match blocking(move || Collector::open(destination, announced, manifest_root)).await?? {
        ControlFlow::Continue(collector) => collector,
        ControlFlow::Break(report) => return Ok(Received::Before(report)),
    };
    link.send(&verdict(offer, verdict_code::ACCEPTED, 0))?;
    report.update(Phase::Transferring, 0, 0);

    let work = async {
        gather(link, offer, collector, cancel, held).await?;
        let Held::Data(data) = held else { unreachable!("gathering ends with this") };
        let sent = within(STALL_TIMEOUT, send_resume_state(link.connection(), offer.transfer_id, &data.sink));
        unless_stopped(link, cancel, sent).await?;
        let seals = receive_units(link, offer, data, &mut report, cancel).await?;
        report.update(Phase::Finishing, offer.total_bytes, offer.total_entries);
        let Held::Data(data) = std::mem::replace(held, Held::Nothing) else { unreachable!("still the same") };
        let (sink, transfer_id) = (data.into_sink().await, offer.transfer_id);
        blocking(move || sink.commit(transfer_id, &seals)).await?
    };
    let (received, ack) = tokio::select! {
        done = work => done?,
        never = keep_alive(link) => match never {},
    };
    // Everything is in its place, even if the sender cannot be told.
    let _ = link.send(&WireFrame::SessionCommitAck(ack));
    Ok(received)
}

/// The disk may take longer than the sender would wait in silence.
async fn keep_alive(link: &PeerLink) -> Infallible {
    loop {
        tokio::time::sleep(HEARTBEAT).await;
        // Versions up to 0.1.4 do not expect this.
        if !link.peer_is_old() {
            let _ = link.send(&heartbeat());
        }
    }
}

/// Read the manifest, then verify what an earlier attempt left, which takes as long as it takes.
async fn gather(
    link: &PeerLink,
    offer: &SessionOffer,
    collector: Collector,
    cancel: &CancelSignal,
    held: &mut Held,
) -> Result<()> {
    *held = Held::Manifest(collector);
    let mut manifest = ManifestReader::new(offer);
    while let Some(entries) = unless_stopped(link, cancel, manifest.next(link.connection())).await? {
        let Held::Manifest(collector) = std::mem::replace(held, Held::Nothing) else { unreachable!("set above") };
        *held = Held::Manifest(blocking(move || collector.add_page(entries)).await??);
    }
    let Held::Manifest(collector) = std::mem::replace(held, Held::Nothing) else { unreachable!("set above") };
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let task = tokio::task::spawn_blocking(move || collector.finish(&stopped));
    *held = Held::Verification { stop, task };
    let Held::Verification { task, .. } = held else { unreachable!("just set") };
    let verified = unless_stopped(link, cancel, async { Ok(task.await) }).await?;
    *held = Held::Nothing;
    let sink = Arc::new(verified.map_err(|err| TransportError::Io(std::io::Error::other(err)))??);
    *held = Held::Data(Data { sink, writes: Arc::new(Semaphore::new(MAX_UNITS)), units: JoinSet::new() });
    Ok(())
}

/// Do `step`, unless the user or the peer ends the transfer first.
async fn unless_stopped<T>(link: &PeerLink, cancel: &CancelSignal, step: impl Future<Output = Result<T>>) -> Result<T> {
    let ended = async {
        loop {
            match link.recv().await {
                Ok(WireFrame::Heartbeat(_)) => {}
                Ok(frame) => return unexpected(frame),
                Err(err) => return err,
            }
        }
    };
    tokio::select! {
        done = step => done,
        err = ended => Err(err),
        reason = cancel.cancelled() => Err(TransportError::Cancelled { reason, by_peer: false }),
    }
}

/// Reads the manifest and holds the sender to its offer.
struct ManifestReader<'a> {
    offer: &'a SessionOffer,
    stream: Option<quinn::RecvStream>,
    hasher: ManifestHasher,
    entries: u64,
    bytes: u64,
    done: bool,
}

impl<'a> ManifestReader<'a> {
    fn new(offer: &'a SessionOffer) -> Self {
        Self { offer, stream: None, hasher: ManifestHasher::default(), entries: 0, bytes: 0, done: false }
    }

    /// The next entries, or `None` when all are there and the manifest is the one offered.
    async fn next(&mut self, connection: &quinn::Connection) -> Result<Option<Vec<ManifestEntry>>> {
        let Some(stream) = &mut self.stream else {
            let mut stream = within(STALL_TIMEOUT, async { Ok(connection.accept_uni().await?) }).await?;
            let mut tag = [0];
            within(STALL_TIMEOUT, async { Ok(stream.read_exact(&mut tag).await?) }).await?;
            if tag != [stream_tag::MANIFEST] {
                return Err(TransportError::Protocol(format!("expected the manifest, got stream {tag:?}")));
            }
            self.stream = Some(stream);
            return Ok(Some(Vec::new()));
        };
        if self.done {
            return match self.hasher.root() == self.offer.manifest_root {
                true => Ok(None),
                false => Err(TransportError::Protocol("the manifest does not match the offer".into())),
            };
        }
        let raw = within(STALL_TIMEOUT, async { Ok(read_envelope(stream, MAX_BULK_FRAME_BYTES).await?) }).await?;
        let raw = raw.ok_or_else(ended_early)?;
        self.hasher.add_page(&encode_raw_envelope(raw.frame_type, &raw.payload, MAX_BULK_FRAME_BYTES)?);
        let WireFrame::ManifestPage(page) = WireFrame::decode(raw)? else { return Ok(Some(Vec::new())) };
        self.entries += page.entries.len() as u64;
        self.bytes = page.entries.iter().fold(self.bytes, |bytes, entry| bytes.saturating_add(entry.size));
        if self.entries > self.offer.total_entries || self.bytes > self.offer.total_bytes {
            return Err(TransportError::Protocol("more than offered".into()));
        }
        if let Some(entry) = page.entries.iter().find(|entry| !self.was_named(entry)) {
            return Err(TransportError::Protocol(format!("entry {} was not named in the offer", entry.index)));
        }
        self.done = page.is_last;
        Ok(Some(page.entries))
    }

    /// People decide by the names in the offer, so nothing else may arrive. Only a full list of
    /// names can be incomplete.
    fn was_named(&self, entry: &ManifestEntry) -> bool {
        let names = &self.offer.top_level_names;
        let top = entry.rel_path.split('/').next().unwrap_or_default();
        self.offer.kind != transfer_kind::FILE
            || names.len() >= MAX_TOP_LEVEL_NAMES
            || names.iter().any(|name| name == top)
    }
}

/// Streams of a sender that gives up end like complete ones, so this says nothing about the reason.
fn ended_early() -> TransportError {
    TransportError::ConnectionLost("a stream ended early".into())
}

async fn send_resume_state(connection: &quinn::Connection, transfer_id: [u8; 16], sink: &Sink) -> Result<()> {
    let mut stream = connection.open_uni().await?;
    stream.write_all(&[stream_tag::RESUME_STATE]).await?;
    for page in resume_pages(transfer_id, &sink.small_bitmap(), sink.chunk_bitmaps()) {
        stream.write_all(&WireFrame::ResumeStatePage(page).encode()?).await?;
    }
    stream.finish()?;
    Ok(())
}

fn resume_pages(transfer_id: [u8; 16], small: &[u8], large: Vec<LargeFileBitmap>) -> Vec<ResumeStatePage> {
    let page = |offset: usize, small: &[u8], large_files| ResumeStatePage {
        transfer_id,
        page_seq: 0,
        is_last: false,
        small_file_bitmap_offset: offset as u32 * 8,
        small_file_bitmap: small.into(),
        large_files,
    };
    let mut pages: Vec<_> = small
        .chunks(MAX_RESUME_PAGE_BYTES)
        .enumerate()
        .map(|(i, bits)| page(i * MAX_RESUME_PAGE_BYTES, bits, Vec::new()))
        .collect();
    let mut batch = Vec::new();
    let mut batch_bytes = 0;
    for file in large {
        let bytes = file.chunk_bitmap.len() + 16;
        if bytes > MAX_RESUME_PAGE_BYTES {
            continue; // A 16 TiB file. It starts over instead.
        }
        if batch_bytes + bytes > MAX_RESUME_PAGE_BYTES {
            pages.push(page(0, &[], std::mem::take(&mut batch)));
            batch_bytes = 0;
        }
        batch_bytes += bytes;
        batch.push(file);
    }
    pages.push(page(0, &[], batch));
    for (seq, page) in pages.iter_mut().enumerate() {
        page.page_seq = seq as u32;
    }
    pages.last_mut().expect("just pushed one").is_last = true;
    pages
}

/// Receive data until the sender asks to commit. Returns the seals to check first.
async fn receive_units(
    link: &PeerLink,
    offer: &SessionOffer,
    data: &mut Data,
    report: &mut Reporter<'_>,
    cancel: &CancelSignal,
) -> Result<Vec<FileSeal>> {
    let Data { sink, writes, units } = data;
    let mut seals = Vec::new();
    let mut committing = false;
    // Every unit brings something new or repeats what arrived damaged. Without a limit, a sender
    // could go on forever.
    let most_units = 64 + 8 * (offer.total_entries + offer.total_bytes / u64::from(CHUNK_SIZE));
    let mut count = 0;
    let activity = Activity::new();
    loop {
        let (bytes, entries) = sink.progress();
        report.update(Phase::Transferring, bytes, entries);
        if committing && units.is_empty() {
            return Ok(seals);
        }
        if count > most_units || seals.len() as u64 > offer.total_entries {
            return Err(TransportError::Protocol("more data than offered".into()));
        }
        tokio::select! {
            stream = link.connection().accept_uni(), if !committing => {
                count += 1;
                let unit = UnitReceiver {
                    transfer_id: offer.transfer_id,
                    sink: Arc::clone(sink),
                    writes: Arc::clone(writes),
                    control: link.control_sender(),
                    activity: activity.clone(),
                };
                units.spawn(unit.receive(stream?));
            }
            Some(done) = units.join_next() => {
                done.map_err(|err| TransportError::Io(std::io::Error::other(err)))??;
            }
            frame = link.recv(), if !committing => {
                activity.touch();
                match frame? {
                    WireFrame::FileSeal(seal) => seals.push(seal),
                    WireFrame::SessionCommit(_) => committing = true,
                    WireFrame::Heartbeat(_) => {}
                    other => return Err(unexpected(other)),
                }
            }
            reason = cancel.cancelled() => {
                return Err(TransportError::Cancelled { reason, by_peer: false });
            }
            () = activity.idle_for(STALL_TIMEOUT) => {
                return Err(TransportError::Stalled(STALL_TIMEOUT.as_secs()));
            }
        }
    }
}

struct UnitReceiver {
    transfer_id: [u8; 16],
    sink: Arc<Sink>,
    writes: Arc<Semaphore>,
    control: ControlSender,
    activity: Activity,
}

impl UnitReceiver {
    async fn receive(self, mut stream: quinn::RecvStream) -> Result<()> {
        // Taken before reading, so it bounds memory as well as disk writes.
        // Released only after `sink`: whoever holds all permits knows that nobody holds that.
        let permit = Arc::clone(&self.writes).acquire_owned().await.expect("never closed");
        let mut tag = [0];
        stream.read_exact(&mut tag).await?;
        let transfer_id = self.transfer_id;
        let sink = self.sink;
        let raw = match tag[0] {
            stream_tag::ARENA | stream_tag::CHUNK => read_envelope(&mut stream, MAX_BULK_FRAME_BYTES).await?,
            other => return Err(TransportError::Protocol(format!("unexpected stream 0x{other:02x}"))),
        };
        let raw = raw.ok_or_else(ended_early)?;
        let ack = match WireFrame::decode(raw)? {
            WireFrame::ArenaHeader(header) => {
                let payload = read_payload(&mut stream, header.payload_bytes, &self.activity).await?;
                blocking(move || {
                    let verified = *blake3::hash(&payload).as_bytes() == header.batch_hash;
                    // Decoding checked that every range lies within the payload.
                    let slice = |offset: u32, len: u32| &payload[offset as usize..(offset + len) as usize];
                    let files: Vec<_> = header.entries.iter().map(|e| (e.file_index, slice(e.offset, e.len))).collect();
                    let written = if verified { sink.write_small(&files) } else { Ok(()) };
                    drop(sink);
                    drop(permit);
                    written?;
                    let arena_seq = header.arena_seq;
                    Ok::<_, StorageError>(WireFrame::ArenaAck(ArenaAck { transfer_id, arena_seq, verified }))
                })
                .await??
            }
            WireFrame::ChunkHeader(header) => {
                let payload = read_payload(&mut stream, header.chunk_len, &self.activity).await?;
                blocking(move || {
                    let (file_index, chunk_index) = (header.file_index, header.chunk_index);
                    let verified = *blake3::hash(&payload).as_bytes() == header.chunk_hash;
                    let write = || sink.write_chunk(file_index, chunk_index, header.chunk_hash, &payload);
                    let written = if verified { write() } else { Ok(()) };
                    drop(sink);
                    drop(permit);
                    written?;
                    let ack = ChunkAck { transfer_id, file_index, chunk_index, verified };
                    Ok::<_, StorageError>(WireFrame::ChunkAck(ack))
                })
                .await??
            }
            other => return Err(unexpected(other)),
        };
        self.activity.touch();
        self.control.send(&ack)
    }
}

async fn read_payload(stream: &mut quinn::RecvStream, len: u32, activity: &Activity) -> Result<Vec<u8>> {
    let mut payload = vec![0; len as usize];
    let mut filled = 0;
    while filled < payload.len() {
        match stream.read(&mut payload[filled..]).await {
            Ok(Some(read)) => filled += read,
            Ok(None) => return Err(TransportError::ConnectionLost("a data stream ended early".into())),
            Err(err) => return Err(TransportError::ConnectionLost(err.to_string())),
        }
        activity.touch();
    }
    Ok(payload)
}

/// Gathers the manifest for one of the destinations.
enum Collector {
    Folder(Box<ManifestBuilder>),
    Text,
    AlreadyStored { report: CommitReport, entries: Vec<ManifestEntry> },
}

impl Collector {
    fn open(
        destination: Destination,
        announced: Announced,
        manifest_root: [u8; 32],
    ) -> Result<ControlFlow<CommitReport, Self>> {
        Ok(ControlFlow::Continue(match destination {
            Destination::Folder { staging_key, options } => {
                match ManifestBuilder::open(staging_key, manifest_root, announced, options)? {
                    Opened::Ready(builder) => Self::Folder(Box::new(builder)),
                    Opened::Stored(report) => return Ok(ControlFlow::Break(report)),
                }
            }
            Destination::Text if announced.entries != 1 || announced.bytes > u64::from(ARENA_MAX_PAYLOAD) => {
                return Err(StorageError::QuotaExceeded("not a single message".into()).into());
            }
            Destination::Text => Self::Text,
            Destination::AlreadyStored(report) => Self::AlreadyStored { report, entries: Vec::new() },
        }))
    }

    fn add_page(mut self, page: Vec<ManifestEntry>) -> Result<Self> {
        match &mut self {
            Self::Folder(builder) => builder.add_page(page)?,
            Self::Text => {}
            Self::AlreadyStored { entries, .. } => entries.extend(page),
        }
        Ok(self)
    }

    fn finish(self, stop: &AtomicBool) -> Result<Sink> {
        Ok(match self {
            Self::Folder(builder) => Sink::Folder(Box::new(builder.finish(stop)?)),
            Self::Text => Sink::Text(Mutex::default()),
            Self::AlreadyStored { report, entries } => Sink::AlreadyStored { report, entries },
        })
    }

    fn discard(self) -> std::result::Result<(), StorageError> {
        match self {
            Self::Folder(builder) => builder.discard(),
            Self::Text | Self::AlreadyStored { .. } => Ok(()),
        }
    }
}

/// Accepts the data for one of the destinations.
enum Sink {
    Folder(Box<StagingSession>),
    Text(Mutex<Option<Vec<u8>>>),
    AlreadyStored { report: CommitReport, entries: Vec<ManifestEntry> },
}

impl Sink {
    fn small_bitmap(&self) -> Vec<u8> {
        match self {
            Self::Folder(session) => {
                let entries = session.entry_count();
                let mut bits = vec![0; entries.div_ceil(8) as usize];
                for index in (0..entries).filter(|index| session.has_small(*index)) {
                    bits[index as usize / 8] |= 1 << (index % 8);
                }
                bits
            }
            Self::Text(_) => Vec::new(),
            Self::AlreadyStored { entries, .. } => vec![0xff; entries.len().div_ceil(8)],
        }
    }

    fn chunk_bitmaps(&self) -> Vec<LargeFileBitmap> {
        match self {
            Self::Folder(session) => {
                let pack = |(file_index, flags): (u32, Vec<bool>)| {
                    let byte = |flags: &[bool]| (0..).zip(flags).fold(0, |byte, (i, flag)| byte | u8::from(*flag) << i);
                    LargeFileBitmap { file_index, chunk_bitmap: flags.chunks(8).map(byte).collect() }
                };
                session.completed_chunks().into_iter().map(pack).collect()
            }
            Self::Text(_) => Vec::new(),
            Self::AlreadyStored { entries, .. } => entries
                .iter()
                .filter(|entry| entry.kind == entry_kind::LARGE_FILE)
                .map(|entry| LargeFileBitmap {
                    file_index: entry.index,
                    chunk_bitmap: vec![0xff; chunk_count(entry.size).div_ceil(8) as usize],
                })
                .collect(),
        }
    }

    fn write_small(&self, files: &[(u32, &[u8])]) -> std::result::Result<(), StorageError> {
        match self {
            Self::Folder(session) => session.write_small(files),
            Self::Text(text) => {
                *text.lock() = files.first().map(|(_, data)| data.to_vec());
                Ok(())
            }
            Self::AlreadyStored { .. } => Ok(()),
        }
    }

    fn write_chunk(&self, file: u32, chunk: u32, hash: [u8; 32], data: &[u8]) -> std::result::Result<(), StorageError> {
        match self {
            Self::Folder(session) => session.write_chunk(file, chunk, hash, data),
            Self::Text(_) => Err(StorageError::QuotaExceeded("a message has no chunks".into())),
            Self::AlreadyStored { .. } => Ok(()),
        }
    }

    /// `(bytes, entries)` safely received so far.
    fn progress(&self) -> (u64, u64) {
        match self {
            Self::Folder(session) => {
                let progress = session.progress();
                (progress.bytes_done, progress.entries_done)
            }
            Self::Text(text) => text.lock().as_ref().map_or((0, 0), |text| (text.len() as u64, 1)),
            Self::AlreadyStored { entries, .. } => (entries.iter().map(|entry| entry.size).sum(), entries.len() as u64),
        }
    }

    fn commit(self, transfer_id: [u8; 16], seals: &[FileSeal]) -> Result<(Received, SessionCommitAck)> {
        let ack = |report: &CommitReport| SessionCommitAck {
            transfer_id,
            committed_entries: report.committed_entries,
            rejected_total: report.rejected_total,
            rejected: report.rejected.clone(),
        };
        match self {
            Self::Folder(session) => {
                for seal in seals {
                    session.seal(seal.file_index, seal.chunk_count, seal.hashlist_root)?;
                }
                let report = session.commit()?;
                let ack = ack(&report);
                Ok((Received::Files(report), ack))
            }
            Self::Text(text) => {
                let text = text.into_inner().ok_or(StorageError::Incomplete { missing: 1 })?;
                let text = String::from_utf8(text)
                    .map_err(|_| TransportError::Protocol("the message is not valid text".into()))?;
                let ack = SessionCommitAck { transfer_id, committed_entries: 1, rejected_total: 0, rejected: vec![] };
                Ok((Received::Text(text), ack))
            }
            Self::AlreadyStored { report, .. } => {
                let ack = ack(&report);
                Ok((Received::Files(report), ack))
            }
        }
    }

    fn discard(self) -> std::result::Result<(), StorageError> {
        match self {
            Self::Folder(session) => session.discard(),
            Self::Text(_) | Self::AlreadyStored { .. } => Ok(()),
        }
    }
}
