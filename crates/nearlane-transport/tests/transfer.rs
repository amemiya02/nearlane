//! Two real endpoints on loopback, exercising transfers from both sides.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use nearlane_identity::{DeviceKey, TrustPolicy};
use nearlane_proto::{
    ALPN_TRANSFER, ArenaEntry, ArenaHeader, Cancel, FileSeal, Hello, MAX_CONTROL_FRAME_BYTES, ManifestEntry,
    ManifestHasher, ManifestPage, SessionCommitAck, SessionOffer, WireFrame, cancel_reason, entry_kind, error_code,
    read_envelope, stream_tag, transfer_kind, verdict_code,
};
use nearlane_storage::{CommitReport, MetadataPolicy, ReceiveOptions, STAGING_DIR_PREFIX, StorageError};
use nearlane_transport::{
    CancelHandle, CancelSignal, Destination, Endpoint, OutgoingTransfer, PeerLink, Phase, Received, TransferProgress,
    TransportError, cancellation, receive_transfer, reject_offer, send_transfer,
};
use tempfile::TempDir;
use tokio::sync::watch;

const CHUNK: usize = 4 << 20;

struct Pair {
    /// The sender's connection, to see what really went over the network.
    wire: quinn::Connection,
    sender: PeerLink,
    receiver: PeerLink,
    _endpoints: [Endpoint; 2],
}

async fn connect() -> Pair {
    let (a_key, b_key) = (DeviceKey::generate(), DeviceKey::generate());
    let local = "127.0.0.1:0".parse().unwrap();
    let a = Endpoint::bind(local, &a_key, "a").unwrap();
    let b = Endpoint::bind(local, &b_key, "b").unwrap();
    let pin = TrustPolicy::PinExact(b_key.spki_hash());
    let dial = async {
        let connection = a.connect(b.local_addr().unwrap(), &a_key, "a", pin, ALPN_TRANSFER).await.unwrap();
        (connection.clone(), PeerLink::initiate(connection, "Alice").await.unwrap())
    };
    let answer = async {
        let connection = b.accept().await.unwrap().await.unwrap();
        PeerLink::accept(connection, "Bob").await.unwrap()
    };
    let ((wire, sender), receiver) = tokio::join!(dial, answer);
    assert_eq!((sender.peer_name(), receiver.peer_name()), ("Bob", "Alice"));
    assert_eq!((sender.peer(), receiver.peer()), (b_key.spki_hash(), a_key.spki_hash()));
    Pair { wire, sender, receiver, _endpoints: [a, b] }
}

fn folder(dest: &Path) -> Destination {
    let options = ReceiveOptions { dest_root: dest.into(), metadata: MetadataPolicy::GUEST, space_reserve_bytes: 0 };
    Destination::Folder { staging_key: [1; 16], options }
}

async fn next_offer(link: &PeerLink) -> SessionOffer {
    match link.recv().await.unwrap() {
        WireFrame::SessionOffer(offer) => offer,
        other => panic!("expected an offer, got {other:?}"),
    }
}

/// Nobody cancels.
static NEVER: LazyLock<CancelSignal> = LazyLock::new(|| cancellation().1);

type Outcome = (Result<SessionCommitAck, TransportError>, Result<Received, TransportError>);

async fn transfer(files: OutgoingTransfer, destination: Destination) -> Outcome {
    let pair = connect().await;
    run(&pair, Arc::new(files), destination, &NEVER, &NEVER).await
}

async fn run(
    pair: &Pair,
    files: Arc<OutgoingTransfer>,
    destination: Destination,
    sender_cancel: &CancelSignal,
    receiver_cancel: &CancelSignal,
) -> Outcome {
    let (tx, rx) = (watch::Sender::default(), watch::Sender::default());
    tokio::join!(send_transfer(&pair.sender, files, &tx, sender_cancel), async {
        let offer = next_offer(&pair.receiver).await;
        receive_transfer(&pair.receiver, &offer, destination, &rx, receiver_cancel).await
    })
}

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&[seed]);
    let mut out = vec![0; len];
    hasher.finalize_xof().fill(&mut out);
    out
}

fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                found.push((rel, None));
                todo.push(path);
            } else {
                found.push((rel, Some(fs::read(path).unwrap())));
            }
        }
    }
    found.sort();
    found
}

/// A folder with every size class around the arena and chunk boundaries.
fn mixed_folder(at: &Path) -> PathBuf {
    let root = at.join("mixed");
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("many")).unwrap();
    for i in 0..300 {
        fs::write(root.join(format!("many/{i}")), bytes(i * 7, i as u8)).unwrap();
    }
    for (name, len) in [
        ("zero", 0),
        ("largest-small", (512 << 10) - 1),
        ("smallest-large", 512 << 10),
        ("one-chunk", CHUNK),
        ("chunk-plus-one", CHUNK + 1),
        ("several", CHUNK * 9 + 123),
    ] {
        fs::write(root.join(name), bytes(len, 9)).unwrap();
    }
    root
}

fn staged(dest: &Path) -> usize {
    let listing = fs::read_dir(dest).into_iter().flatten().flatten();
    listing.filter(|e| e.file_name().to_string_lossy().starts_with(STAGING_DIR_PREFIX)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mixed_folder_arrives_identical() {
    let tmp = TempDir::new().unwrap();
    let source = mixed_folder(tmp.path());
    let dest = tmp.path().join("dest");
    let files = OutgoingTransfer::files([1; 16], std::slice::from_ref(&source), false).unwrap();
    let entries = files.total_entries();
    let (sent, received) = transfer(files, folder(&dest)).await;
    assert_eq!(sent.unwrap().committed_entries, entries);
    let Received::Files(report) = received.unwrap() else { panic!("not files") };
    assert_eq!(report.saved, [dest.join("mixed")]);
    assert!(tree(&source) == tree(&dest.join("mixed")));
    assert_eq!(staged(&dest), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_arrives_without_touching_the_disk() {
    let text = "你好, 👋\n".repeat(1000);
    let message = OutgoingTransfer::text([1; 16], text.clone()).unwrap();
    let (sent, received) = transfer(message, Destination::Text).await;
    assert_eq!(sent.unwrap().committed_entries, 1);
    assert_eq!(received.unwrap(), Received::Text(text));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_offer_tells_the_sender_why() {
    let pair = connect().await;
    let message = Arc::new(OutgoingTransfer::text([1; 16], "hi".into()).unwrap());
    let progress = watch::Sender::default();
    let (sent, ()) = tokio::join!(send_transfer(&pair.sender, message, &progress, &NEVER), async {
        let offer = next_offer(&pair.receiver).await;
        reject_offer(&pair.receiver, &offer, verdict_code::DECLINED, 0).unwrap();
    });
    assert!(matches!(sent, Err(TransportError::Declined { code: verdict_code::DECLINED, .. })));
    assert_eq!(progress.borrow().phase, Phase::WaitingForApproval);
}

#[tokio::test(flavor = "multi_thread")]
async fn both_people_see_the_same_code() {
    let pair = connect().await;
    let files = Arc::new(OutgoingTransfer::text([1; 16], "hi".into()).unwrap());
    let progress = watch::Sender::default();
    let (_, ()) = tokio::join!(send_transfer(&pair.sender, files, &progress, &NEVER), async {
        let mut offer = next_offer(&pair.receiver).await;
        let shown = pair.sender.sas_code(None).unwrap().unwrap();
        assert_eq!(pair.receiver.sas_code(Some(&offer)).unwrap(), Some(shown));
        // Somebody in between who picks a number after seeing ours is caught.
        offer.sas_reveal[0] ^= 1;
        assert!(pair.receiver.sas_code(Some(&offer)).is_err() && pair.receiver.sas_code(None).is_err());
        reject_offer(&pair.receiver, &offer, verdict_code::DECLINED, 0).unwrap();
    });
}

/// Before anything arrived, and when continuing a transfer after the disk filled up.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_is_reported_with_the_missing_amount() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("dest");
    let (_, files) = big_file(tmp.path(), 40);
    let full = || {
        let Destination::Folder { staging_key, options } = folder(&dest) else { unreachable!() };
        Destination::Folder { staging_key, options: ReceiveOptions { space_reserve_bytes: u64::MAX / 2, ..options } }
    };
    for part in [0, files.total_bytes() / 4] {
        if part > 0 {
            let _ = interrupted(&files, &dest, part, |pair, _, _| pair.wire.close(1u32.into(), b"")).await;
            assert_eq!(staged(&dest), 1);
        }
        let pair = connect().await;
        let (sent, received) = run(&pair, Arc::clone(&files), full(), &NEVER, &NEVER).await;
        assert!(
            matches!(
                sent,
                Err(TransportError::Declined { code: verdict_code::INSUFFICIENT_SPACE, missing_bytes })
                    if missing_bytes > 0
            ),
            "{sent:?}"
        );
        assert!(matches!(received, Err(TransportError::Storage(StorageError::InsufficientSpace { .. }))));
    }
}

/// Run a transfer until `stop_after` bytes have arrived, then do `interrupt`.
async fn interrupted(
    files: &Arc<OutgoingTransfer>,
    dest: &Path,
    stop_after: u64,
    interrupt: impl FnOnce(&Pair, &CancelHandle, &CancelHandle),
) -> (Outcome, TransferProgress) {
    let pair = connect().await;
    let (sender_handle, sender_cancel) = cancellation();
    let (receiver_handle, receiver_cancel) = cancellation();
    let progress = watch::Sender::<TransferProgress>::default();
    let mut watching = progress.subscribe();
    let (sent, received, ()) = tokio::join!(
        send_transfer(&pair.sender, Arc::clone(files), &progress, &sender_cancel),
        async {
            let offer = next_offer(&pair.receiver).await;
            let progress = watch::Sender::default();
            receive_transfer(&pair.receiver, &offer, folder(dest), &progress, &receiver_cancel).await
        },
        async {
            watching.wait_for(|p| p.bytes_done >= stop_after).await.unwrap();
            interrupt(&pair, &sender_handle, &receiver_handle);
        }
    );
    let last = *progress.borrow();
    ((sent, received), last)
}

fn big_file(at: &Path, chunks: usize) -> (PathBuf, Arc<OutgoingTransfer>) {
    let path = at.join("big.bin");
    fs::write(&path, bytes(CHUNK * chunks, 3)).unwrap();
    let files = OutgoingTransfer::files([1; 16], std::slice::from_ref(&path), false).unwrap();
    (path, Arc::new(files))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_connection_resumes_without_resending() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("dest");
    let (path, files) = big_file(tmp.path(), 40);
    let half = files.total_bytes() / 2;
    let (outcome, _) = interrupted(&files, &dest, half, |pair, _, _| pair.wire.close(1u32.into(), b"")).await;
    assert!(outcome.0.is_err() && outcome.1.is_err());
    assert_eq!(staged(&dest), 1);
    assert!(!dest.join("big.bin").exists());

    let pair = connect().await;
    let progress = watch::Sender::<TransferProgress>::default();
    let mut watching = progress.subscribe();
    let first_report = async { watching.wait_for(|p| p.bytes_done > 0).await.unwrap().bytes_done };
    let (sent, received, resumed_from) = tokio::join!(
        send_transfer(&pair.sender, Arc::clone(&files), &progress, &NEVER),
        async {
            let offer = next_offer(&pair.receiver).await;
            let progress = watch::Sender::default();
            let mut watching = progress.subscribe();
            let (result, already_there) =
                tokio::join!(receive_transfer(&pair.receiver, &offer, folder(&dest), &progress, &NEVER), async {
                    watching.wait_for(|p| p.bytes_done > 0).await.unwrap().bytes_done
                });
            assert!(already_there >= half, "resumed from {already_there}, expected at least {half}");
            result
        },
        first_report
    );
    assert!(resumed_from > 0);
    sent.unwrap();
    received.unwrap();
    let sent_bytes = pair.wire.stats().udp_tx.bytes;
    assert!(sent_bytes < files.total_bytes() * 6 / 10, "sent {sent_bytes} of {}", files.total_bytes());
    assert!(fs::read(dest.join("big.bin")).unwrap() == fs::read(path).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn either_side_can_cancel_and_nothing_is_left_behind() {
    for sender_cancels in [true, false] {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("dest");
        let (_, files) = big_file(tmp.path(), 40);
        let (outcome, _) = interrupted(&files, &dest, 1, |_, sender, receiver| {
            let side = if sender_cancels { sender } else { receiver };
            side.cancel(cancel_reason::USER_CANCELLED);
        })
        .await;
        let by_peer = |err| match err {
            TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, by_peer } => by_peer,
            other => panic!("expected a cancellation, got {other:?}"),
        };
        assert_eq!(by_peer(outcome.0.unwrap_err()), !sender_cancels);
        assert_eq!(by_peer(outcome.1.unwrap_err()), sender_cancels);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0, "cancelled data must be deleted");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_before_any_data_leaves_nothing_behind() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("dest");
    let pair = connect().await;
    let offer = SessionOffer {
        transfer_id: [1; 16],
        manifest_root: [2; 32],
        kind: transfer_kind::FILE,
        total_entries: 1,
        total_bytes: 1,
        max_file_bytes: 1,
        top_level_names: vec!["a".into()],
        preview: None,
        sas_reveal: [0; 32],
    };
    let (handle, cancel) = cancellation();
    let progress = watch::Sender::default();
    let (received, ()) =
        tokio::join!(receive_transfer(&pair.receiver, &offer, folder(&dest), &progress, &cancel), async {
            assert!(matches!(pair.sender.recv().await.unwrap(), WireFrame::SessionVerdict(_)));
            assert_eq!(staged(&dest), 1);
            handle.cancel(cancel_reason::USER_CANCELLED);
        });
    assert!(matches!(received, Err(TransportError::Cancelled { by_peer: false, .. })), "{received:?}");
    assert_eq!(staged(&dest), 0);
}

/// An offer of one file with one byte, and the stream with its manifest.
fn one_file(kind: u8, size: u64) -> (SessionOffer, Vec<u8>) {
    let entry = ManifestEntry { index: 0, kind, rel_path: "a".into(), size, mtime_ns: 0, exec: false };
    let page = ManifestPage { transfer_id: [1; 16], page_seq: 0, is_last: true, entries: vec![entry] };
    let page = WireFrame::ManifestPage(page).encode().unwrap();
    let mut hasher = ManifestHasher::default();
    hasher.add_page(&page);
    let offer = SessionOffer {
        transfer_id: [1; 16],
        manifest_root: hasher.root(),
        kind: transfer_kind::FILE,
        total_entries: 1,
        total_bytes: 1,
        max_file_bytes: 1,
        top_level_names: vec!["a".into()],
        preview: None,
        sas_reveal: [0; 32],
    };
    (offer, [&[stream_tag::MANIFEST][..], &page].concat())
}

async fn send_stream(pair: &Pair, bytes: &[u8]) {
    let mut stream = pair.wire.open_uni().await.unwrap();
    // The receiver may have ended the transfer already.
    let _ = stream.write_all(bytes).await;
}

/// Streams that the sender abandons end like complete ones, and before the reason arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_stream_is_not_mistaken_for_a_faulty_one() {
    let (offer, manifest) = one_file(entry_kind::SMALL_FILE, 1);
    // Within the manifest, and within the data that follows it.
    for streams in [vec![&manifest[..1]], vec![&manifest[..], &[stream_tag::ARENA]]] {
        let tmp = TempDir::new().unwrap();
        let pair = connect().await;
        let progress = watch::Sender::default();
        let (received, ()) =
            tokio::join!(receive_transfer(&pair.receiver, &offer, folder(tmp.path()), &progress, &NEVER), async {
                for bytes in streams {
                    send_stream(&pair, bytes).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                let cancel = Cancel { transfer_id: [1; 16], reason: cancel_reason::USER_CANCELLED };
                pair.sender.send(&WireFrame::Cancel(cancel)).unwrap();
            });
        assert!(
            matches!(received, Err(TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, by_peer: true })),
            "{received:?}"
        );
        assert_eq!(staged(tmp.path()), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_cannot_go_on_forever() {
    let (offer, manifest) = one_file(entry_kind::SMALL_FILE, 1);
    let header = WireFrame::ArenaHeader(ArenaHeader {
        transfer_id: [1; 16],
        arena_seq: 0,
        payload_bytes: 1,
        batch_hash: *blake3::hash(b"x").as_bytes(),
        entries: vec![ArenaEntry { file_index: 0, offset: 0, len: 1 }],
    });
    let arena = [&[stream_tag::ARENA][..], &header.encode().unwrap(), b"x"].concat();
    let seal = FileSeal { transfer_id: [1; 16], file_index: 0, chunk_count: 1, hashlist_root: [0; 32] };
    for repeats_data in [true, false] {
        let tmp = TempDir::new().unwrap();
        let pair = connect().await;
        let progress = watch::Sender::default();
        let sending = async {
            send_stream(&pair, &manifest).await;
            assert!(matches!(pair.sender.recv().await.unwrap(), WireFrame::SessionVerdict(_)));
            for _ in 0..100 {
                if repeats_data {
                    send_stream(&pair, &arena).await;
                    pair.sender.recv().await.unwrap();
                } else {
                    pair.sender.send(&WireFrame::FileSeal(seal.clone())).unwrap();
                }
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
        };
        let received = tokio::select! {
            received = receive_transfer(&pair.receiver, &offer, folder(tmp.path()), &progress, &NEVER) => received,
            () = sending => panic!("the receiver does not mind"),
        };
        assert!(matches!(received, Err(TransportError::Protocol(_))), "{received:?}");
    }
}

/// The answer for a transfer that is there already contains a bit for each part of each file.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_offer_cannot_claim_more_than_it_offers() {
    let (offer, manifest) = one_file(entry_kind::LARGE_FILE, u64::MAX);
    let pair = connect().await;
    let report = CommitReport { committed_entries: 1, rejected_total: 0, rejected: vec![], saved: vec![] };
    let progress = watch::Sender::default();
    let again = Destination::AlreadyStored(report);
    let (received, ()) =
        tokio::join!(receive_transfer(&pair.receiver, &offer, again, &progress, &NEVER), send_stream(&pair, &manifest));
    assert!(matches!(received, Err(TransportError::Protocol(_))), "{received:?}");
}

/// Otherwise it would take the broken streams for a bad connection, and try again.
#[tokio::test(flavor = "multi_thread")]
async fn the_sender_learns_of_a_cancellation_before_the_cleanup() {
    let tmp = TempDir::new().unwrap();
    let (source, dest) = (tmp.path().join("source"), tmp.path().join("dest"));
    fs::create_dir_all(source.join("many")).unwrap();
    for i in 0..3000 {
        fs::write(source.join(format!("many/{i}")), "x").unwrap();
    }
    fs::write(source.join("large"), bytes(CHUNK * 40, 3)).unwrap();
    let files = Arc::new(OutgoingTransfer::files([1; 16], &[source], false).unwrap());
    let pair = connect().await;
    let (handle, cancel) = cancellation();
    let (tx, rx) = (watch::Sender::default(), watch::Sender::<TransferProgress>::default());
    let mut watching = rx.subscribe();
    let ((sent, left), received, ()) = tokio::join!(
        async { (send_transfer(&pair.sender, files, &tx, &NEVER).await, staged(&dest)) },
        async {
            let offer = next_offer(&pair.receiver).await;
            receive_transfer(&pair.receiver, &offer, folder(&dest), &rx, &cancel).await
        },
        async {
            watching.wait_for(|p| p.entries_done >= 3000).await.unwrap();
            handle.cancel(cancel_reason::USER_CANCELLED);
        }
    );
    assert!(matches!(sent, Err(TransportError::Cancelled { by_peer: true, .. })), "{sent:?}");
    assert!(matches!(received, Err(TransportError::Cancelled { by_peer: false, .. })), "{received:?}");
    assert_eq!((left, staged(&dest)), (1, 0));
}

/// Newer receivers send them while their disk is busy.
#[tokio::test(flavor = "multi_thread")]
async fn heartbeats_of_the_receiver_do_not_disturb() {
    let tmp = TempDir::new().unwrap();
    let files = Arc::new(OutgoingTransfer::files([1; 16], &[mixed_folder(tmp.path())], false).unwrap());
    let pair = connect().await;
    let (tx, rx) = (watch::Sender::default(), watch::Sender::<TransferProgress>::default());
    let mut watching = rx.subscribe();
    let dest = tmp.path().join("dest");
    let (sent, received) = tokio::join!(send_transfer(&pair.sender, files, &tx, &NEVER), async {
        let offer = next_offer(&pair.receiver).await;
        let beats = async {
            watching.wait_for(|p| p.phase != Phase::WaitingForApproval).await.unwrap();
            loop {
                let beat = nearlane_proto::Heartbeat { seq: 0, timestamp_ms: 0 };
                pair.receiver.send(&WireFrame::Heartbeat(beat)).unwrap();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::select! {
            received = receive_transfer(&pair.receiver, &offer, folder(&dest), &rx, &NEVER) => received,
            () = beats => unreachable!(),
        }
    });
    received.unwrap();
    sent.unwrap();
}

/// Versions up to 0.1.4 would give up at a frame that they do not expect.
#[tokio::test(flavor = "multi_thread")]
async fn only_newer_senders_hear_that_the_receiver_is_still_there() {
    async fn hears_it(sas: [u8; 32]) -> bool {
        let (a_key, b_key, dest) = (DeviceKey::generate(), DeviceKey::generate(), TempDir::new().unwrap());
        let [a, b] = [&a_key, &b_key].map(|key| Endpoint::bind("127.0.0.1:0".parse().unwrap(), key, "x").unwrap());
        let pin = TrustPolicy::PinExact(b_key.spki_hash());
        let (dialled, accepted) =
            tokio::join!(a.connect(b.local_addr().unwrap(), &a_key, "a", pin, ALPN_TRANSFER), async {
                b.accept().await.unwrap().await.unwrap()
            });
        let connection = dialled.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        let hello = Hello { proto_major: 1, proto_minor: 0, caps: 0, link_id: [1; 16], device_name: "a".into(), sas };
        send.write_all(&WireFrame::Hello(hello).encode().unwrap()).await.unwrap();
        let link = PeerLink::accept(accepted, "b").await.unwrap();
        let (offer, _) = one_file(entry_kind::SMALL_FILE, 1);
        let progress = watch::Sender::default();
        // The manifest never comes.
        tokio::select! {
            done = receive_transfer(&link, &offer, folder(dest.path()), &progress, &NEVER) => panic!("{done:?}"),
            heard = tokio::time::timeout(Duration::from_secs(14), async {
                loop {
                    let raw = read_envelope(&mut recv, MAX_CONTROL_FRAME_BYTES).await.unwrap().unwrap();
                    if matches!(WireFrame::decode(raw).unwrap(), WireFrame::Heartbeat(_)) {
                        break;
                    }
                }
            }) => heard.is_ok(),
        }
    }
    assert_eq!(tokio::join!(hears_it([1; 32]), hears_it([0; 32])), (true, false));
}

/// A drive may just have been unplugged.
#[tokio::test(flavor = "multi_thread")]
async fn what_arrived_is_kept_when_the_source_cannot_be_read() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("dest");
    let (path, files) = big_file(tmp.path(), 40);
    let (outcome, _) = interrupted(&files, &dest, 1, |_, _, _| fs::remove_file(&path).unwrap()).await;
    assert!(matches!(&outcome.0, Err(TransportError::SourceUnreadable { .. })), "{outcome:?}");
    assert!(matches!(&outcome.1, Err(TransportError::Remote { code: error_code::SOURCE_UNREADABLE, .. })));
    assert_eq!(staged(&dest), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changes_mid_transfer_is_never_delivered_torn() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("dest");
    let (path, files) = big_file(tmp.path(), 40);
    let (outcome, _) = interrupted(&files, &dest, 1, |_, _, _| {
        use std::io::Write;
        fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"more").unwrap();
    })
    .await;
    assert!(matches!(outcome.0, Err(TransportError::SourceChanged(changed)) if changed == path));
    assert!(matches!(outcome.1, Err(TransportError::Remote { code: error_code::SOURCE_CHANGED, .. })));
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_arrives_is_what_the_offer_named() {
    let (source, dest) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let file = source.path().join("Invoice.command");
    fs::write(&file, "#!/bin/sh").unwrap();
    let files = Arc::new(OutgoingTransfer::files([3; 16], &[file], false).unwrap());
    let pair = connect().await;
    let (tx, rx) = (watch::Sender::default(), watch::Sender::default());
    let (_, received) = tokio::join!(send_transfer(&pair.sender, files, &tx, &NEVER), async {
        let mut offer = next_offer(&pair.receiver).await;
        offer.top_level_names = vec!["photo.jpg".into()];
        receive_transfer(&pair.receiver, &offer, folder(dest.path()), &rx, &NEVER).await
    });
    assert!(matches!(received, Err(TransportError::Protocol(_))), "{received:?}");
    assert_eq!(tree(dest.path()), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_of_a_stored_transfer_is_confirmed_without_a_second_copy() {
    let tmp = TempDir::new().unwrap();
    let source = mixed_folder(tmp.path());
    let dest = tmp.path().join("dest");
    let files = Arc::new(OutgoingTransfer::files([1; 16], &[source], false).unwrap());
    let pair = connect().await;
    let (_, received) = run(&pair, Arc::clone(&files), folder(&dest), &NEVER, &NEVER).await;
    let Received::Files(report) = received.unwrap() else { panic!("not files") };

    let again = Destination::AlreadyStored(CommitReport { saved: vec![], ..report.clone() });
    let (sent, _) = run(&pair, files, again, &NEVER, &NEVER).await;
    assert_eq!(sent.unwrap().committed_entries, report.committed_entries);
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn connecting_to_the_wrong_device_is_refused() {
    let key = DeviceKey::generate;
    let local = "127.0.0.1:0".parse().unwrap();
    let a = Endpoint::bind(local, &key(), "a").unwrap();
    let b = Arc::new(Endpoint::bind(local, &key(), "b").unwrap());
    let accepting = Arc::clone(&b);
    tokio::spawn(async move {
        while let Some(incoming) = accepting.accept().await {
            drop(incoming.await)
        }
    });
    let someone_else = TrustPolicy::PinExact(key().spki_hash());
    let result = a.connect(b.local_addr().unwrap(), &key(), "a", someone_else, ALPN_TRANSFER).await;
    assert!(matches!(result, Err(TransportError::IdentityMismatch)), "{result:?}");
}

#[tokio::test]
async fn nothing_connects_beyond_the_local_network() {
    let key = DeviceKey::generate();
    let endpoint = Endpoint::bind("127.0.0.1:0".parse().unwrap(), &key, "a").unwrap();
    // Set aside for documentation, so nobody is there if this fails.
    let outside = "203.0.113.1:53318".parse().unwrap();
    let result = endpoint.connect(outside, &key, "a", TrustPolicy::AcceptAnyP256, ALPN_TRANSFER).await;
    assert!(result.unwrap_err().to_string().contains("not on the local network"));
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_control_frames_survive_an_immediate_close() {
    let Pair { sender, receiver, _endpoints, .. } = connect().await;
    let heartbeat = |seq| WireFrame::Heartbeat(nearlane_proto::Heartbeat { seq, timestamp_ms: 0 });
    for seq in 0..500 {
        sender.send(&heartbeat(seq)).unwrap();
    }
    let read_all = async {
        for seq in 0..500 {
            // Abandoning a read must never lose or split a frame.
            let read = tokio::time::timeout(Duration::from_micros(seq % 3), receiver.recv()).await;
            let frame = match read {
                Ok(frame) => frame,
                Err(_abandoned) => receiver.recv().await,
            };
            assert_eq!(frame.unwrap(), heartbeat(seq));
        }
    };
    tokio::join!(sender.close(), read_all);
}
