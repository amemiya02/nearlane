//! Whole engines talking to each other, driven the way apps drive them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nearlane_core::{
    Approval, ApprovalKind, Device, Direction, Engine, EngineConfig, ErrorCode, PairingAttempt, PairingStatus, Request,
    Snapshot, Status, Transfer,
};
use nearlane_identity::{DeviceKey, FleetRoster, TrustPolicy, sas_commitment};
use nearlane_proto::{
    ALPN_PAIR, ALPN_TRANSFER, Cancel, Hello, MAX_CONTROL_FRAME_BYTES, PROTO_MAJOR, PROTO_MINOR, PairConfirm, PairHello,
    PairProof, SessionOffer, WireFrame, cancel_reason, pair_mode, read_envelope, transfer_kind, verdict_code,
};
use nearlane_storage::STAGING_DIR_PREFIX;
use nearlane_transport::{
    CancelSignal, Endpoint, OutgoingTransfer, PeerLink, TransferProgress, cancellation, send_transfer,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::watch;

struct Node {
    engine: Arc<Engine>,
    home: TempDir,
}

fn config(home: &Path, name: &str, port: u16) -> EngineConfig {
    EngineConfig {
        bind: ([127, 0, 0, 1], port).into(),
        discovery: false,
        space_reserve_bytes: 0,
        ..EngineConfig::new(home.join("data"), name.into(), home.join("received"))
    }
}

async fn node(name: &str) -> Node {
    let home = TempDir::new().unwrap();
    let engine = Engine::start(config(home.path(), name, 0)).await.unwrap();
    Node { engine, home }
}

impl Node {
    fn snapshot(&self) -> Snapshot {
        self.engine.snapshot()
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.snapshot().this_device.port)
    }

    fn id(&self) -> String {
        self.snapshot().this_device.id
    }

    async fn call(&self, request: Request) -> Value {
        self.engine.call(request.clone()).await.unwrap_or_else(|err| panic!("{request:?}: {err}"))
    }

    async fn fails(&self, request: Request) -> ErrorCode {
        self.engine.call(request).await.unwrap_err().code
    }

    /// Follow the snapshots until `wanted` finds something.
    async fn until<T>(&self, what: &str, wanted: impl Fn(&Snapshot) -> Option<T>) -> T {
        let follow = async {
            let mut snapshot = self.snapshot();
            loop {
                if let Some(found) = wanted(&snapshot) {
                    return found;
                }
                let next = self.call(Request::Wait { revision: snapshot.revision }).await;
                snapshot = serde_json::from_value(next).unwrap();
            }
        };
        match tokio::time::timeout(Duration::from_secs(60), follow).await {
            Ok(found) => found,
            Err(_) => panic!("never saw {what}; last state: {:#?}", self.snapshot()),
        }
    }

    async fn approval(&self) -> Approval {
        self.until("an approval", |s| s.approvals.first().cloned()).await
    }

    async fn answer(&self, id: &str, accept: bool) {
        self.call(Request::Answer { id: id.into(), accept, block: false }).await;
    }

    async fn attempt(&self, status: PairingStatus) -> PairingAttempt {
        let wanted = |s: &Snapshot| s.pairing.attempt.clone().filter(|attempt| attempt.status == status);
        self.until(&format!("pairing to be {status:?}"), wanted).await
    }

    /// Whatever came of it.
    async fn pairing_is_over(&self) {
        let over = |status| matches!(status, PairingStatus::Paired | PairingStatus::Failed);
        self.until("the end of pairing", |s| s.pairing.attempt.as_ref().filter(|a| over(a.status)).map(drop)).await;
    }

    async fn transfer(&self, status: Status) -> Transfer {
        let wanted = |s: &Snapshot| s.transfers.first().cloned().filter(|transfer| transfer.status == status);
        self.until(&format!("a transfer to be {status:?}"), wanted).await
    }

    async fn send(&self, to: &str, paths: &[PathBuf]) -> String {
        let request = Request::Send { to: to.into(), paths: paths.into(), follow_symlinks: false };
        self.call(request).await["id"].as_str().unwrap().to_owned()
    }

    fn file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.home.path().join("files").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn received(&self, name: &str) -> PathBuf {
        self.home.path().join("received").join(name)
    }

    fn own_devices(&self) -> Vec<Device> {
        self.snapshot().devices.into_iter().filter(|device| device.trusted).collect()
    }

    fn trusts(&self, other: &Node) -> bool {
        self.own_devices().iter().any(|device| device.id == other.id())
    }

    /// Announcements would come too late for small transfers.
    async fn until_arriving(&self) {
        while received_all(self).is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Too short to be announced, but there if one looks.
    async fn until_storing(&self) {
        let start = Instant::now();
        while !self.snapshot().transfers.first().is_some_and(|t| t.status == Status::Finishing) {
            assert!(start.elapsed() < Duration::from_secs(60), "never stored: {:#?}", self.snapshot().transfers);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Stop and start again at the same address.
    async fn restart(self, name: &str) -> Self {
        let port = self.snapshot().this_device.port;
        self.engine.shutdown().await;
        let home = self.home;
        Self { engine: Engine::start(config(home.path(), name, port)).await.unwrap(), home }
    }
}

/// `joining` scans the invitation of `inviting`.
async fn pair(joining: &Node, inviting: &Node) {
    let invitation = inviting.call(Request::PairOpen).await;
    // Tests listen on the loopback address only, which invitations leave out.
    let uri = invitation["uri"].as_str().unwrap();
    let uri = format!("{}&addrs=127.0.0.1:9,{}", uri.split("&addrs").next().unwrap(), inviting.address());
    joining.call(Request::PairJoin { uri }).await;
    joining.attempt(PairingStatus::Paired).await;
    inviting.attempt(PairingStatus::Paired).await;
    assert!(joining.trusts(inviting) && inviting.trusts(joining));
}

/// A device under full control of the test.
struct Stranger {
    key: DeviceKey,
    endpoint: Endpoint,
}

impl Stranger {
    fn new() -> Self {
        let key = DeviceKey::generate();
        Self { endpoint: Endpoint::bind(([127, 0, 0, 1], 0).into(), &key, "s").unwrap(), key }
    }

    async fn connect(&self, to: &Node) -> PeerLink {
        let (address, policy) = (to.address().parse().unwrap(), TrustPolicy::AcceptAnyP256);
        let connection = self.endpoint.connect(address, &self.key, "s", policy, ALPN_TRANSFER).await.unwrap();
        PeerLink::initiate(connection, "s").await.unwrap()
    }

    async fn send(&self, to: &Node, id: [u8; 16], files: &[PathBuf], cancel: &CancelSignal) -> Result<u64, String> {
        let link = self.connect(to).await;
        let files = OutgoingTransfer::files(id, files, false).unwrap();
        let progress = watch::Sender::new(TransferProgress::default());
        let sent = send_transfer(&link, Arc::new(files), &progress, cancel).await;
        sent.map(|ack| ack.committed_entries).map_err(|err| err.to_string())
    }
}

fn offer(id: u8) -> SessionOffer {
    SessionOffer {
        transfer_id: [id; 16],
        manifest_root: [0; 32],
        kind: transfer_kind::FILE,
        total_entries: 1,
        total_bytes: 1,
        max_file_bytes: 1,
        top_level_names: vec!["a.txt".into()],
        preview: None,
        sas_reveal: [0; 32],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn own_devices_exchange_files_without_questions() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    assert_eq!(b.own_devices()[0].name, "a");

    a.file("album/1.txt", b"one");
    a.file("album/deep/2.txt", b"two");
    // Two files that share a name must both arrive.
    let (x, y) = (a.file("x/report.pdf", b"from x"), a.file("y/report.pdf", b"from y"));
    a.send(&b.id(), &[x, a.home.path().join("files/album"), y]).await;
    let sent = a.transfer(Status::Completed).await;
    assert_eq!((sent.rejected, sent.skipped, sent.bytes_done), (0, 0, 18));
    let received = b.transfer(Status::Completed).await;
    assert_eq!((received.direction, received.trusted, received.saved.len()), (Direction::Receive, true, 3));
    assert_eq!(fs::read(b.received("album/deep/2.txt")).unwrap(), b"two");
    let reports = [fs::read(b.received("report.pdf")).unwrap(), fs::read(b.received("report (2).pdf")).unwrap()];
    assert_eq!(reports, [b"from x", b"from y"]);

    // And the other way round, though only `a` ever connected.
    b.send(&a.id(), &[b.file("back.txt", b"hello")]).await;
    b.transfer(Status::Completed).await;
    assert_eq!(fs::read(a.received("back.txt")).unwrap(), b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_works_once() {
    let (a, b, c) = (node("a").await, node("b").await, node("c").await);
    let invitation = b.call(Request::PairOpen).await;
    let uri = invitation["uri"].as_str().unwrap();
    let uri = format!("{}&addrs={}", uri.split("&addrs").next().unwrap(), b.address());
    // Not even if two devices scan it at the same moment.
    tokio::join!(a.call(Request::PairJoin { uri: uri.clone() }), c.call(Request::PairJoin { uri }));
    let over = |s: &Snapshot| {
        s.pairing.attempt.clone().filter(|a| matches!(a.status, PairingStatus::Paired | PairingStatus::Failed))
    };
    let (for_a, for_c) = tokio::join!(a.until("a result", over), c.until("a result", over));
    let refused = if for_a.status == PairingStatus::Paired { for_c } else { for_a };
    assert_eq!(refused.error.unwrap().code, ErrorCode::Declined);
    b.attempt(PairingStatus::Paired).await;
    assert_eq!(b.own_devices().len(), 1);
    assert_eq!(a.own_devices().len() + c.own_devices().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_by_code_needs_both_people() {
    let (a, b) = (node("a").await, node("b").await);
    a.call(Request::PairRequest { to: b.address() }).await;
    let request = b.approval().await;
    let comparing = a.attempt(PairingStatus::Comparing).await;
    assert_eq!(request.kind, ApprovalKind::Pairing);
    assert_eq!(comparing.code.as_ref(), Some(&request.code));

    // Whoever answers says yes. That alone must not make `a` trust it.
    b.answer(&request.id, true).await;
    b.attempt(PairingStatus::Waiting).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!a.trusts(&b) && !b.trusts(&a));
    a.call(Request::PairConfirm).await;
    a.attempt(PairingStatus::Paired).await;
    b.attempt(PairingStatus::Paired).await;
    assert!(a.trusts(&b) && b.trusts(&a));
}

/// Networks give addresses to one device after another.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_at_the_address_of_an_absent_one_can_be_paired() {
    let (a, b, c) = (node("a").await, node("b").await, node("c").await);
    pair(&a, &b).await;
    let address = b.address();
    assert_eq!(a.fails(Request::PairRequest { to: b.id() }).await, ErrorCode::InvalidRequest);
    b.engine.shutdown().await;
    let port = address.rsplit(':').next().unwrap().parse().unwrap();
    c.engine.shutdown().await;
    let c = Node { engine: Engine::start(config(c.home.path(), "c", port)).await.unwrap(), home: c.home };
    a.call(Request::PairRequest { to: address }).await;
    assert_eq!(c.approval().await.kind, ApprovalKind::Pairing);
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_ends_when_either_person_disagrees() {
    let (a, b) = (node("a").await, node("b").await);
    a.call(Request::PairRequest { to: b.address() }).await;
    b.answer(&b.approval().await.id, false).await;
    assert_eq!(a.attempt(PairingStatus::Failed).await.error.unwrap().code, ErrorCode::Declined);

    // The codes differ: `a` cancels after `b` accepted.
    a.call(Request::PairRequest { to: b.address() }).await;
    b.answer(&b.approval().await.id, true).await;
    b.attempt(PairingStatus::Waiting).await;
    a.call(Request::PairCancel).await;
    b.attempt(PairingStatus::Failed).await;

    // `a` gives up before `b` answers.
    a.call(Request::PairRequest { to: b.address() }).await;
    b.approval().await;
    a.call(Request::PairCancel).await;
    b.until("the request to go away", |s| s.approvals.is_empty().then_some(())).await;
    assert!(!a.trusts(&b) && !b.trusts(&a));
}

/// Codes that differ mean that somebody sits in between, and whoever that is has long said yes.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_never_counts_as_agreement() {
    let (a, b) = (node("a").await, node("b").await);
    for round in 0..12 {
        a.call(Request::PairRequest { to: b.address() }).await;
        b.answer(&b.approval().await.id, true).await;
        b.attempt(PairingStatus::Waiting).await;
        // The answer arrives while the person still compares.
        tokio::time::sleep(Duration::from_millis(50)).await;
        a.call(Request::PairCancel).await;
        b.pairing_is_over().await;
        assert!(!a.trusts(&b) && !b.trusts(&a), "round {round}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_can_confirm_what_the_other_side_has_cancelled() {
    let (a, b) = (node("a").await, node("b").await);
    a.call(Request::PairRequest { to: b.address() }).await;
    b.answer(&b.approval().await.id, true).await;
    a.attempt(PairingStatus::Comparing).await;
    b.attempt(PairingStatus::Waiting).await;
    b.call(Request::PairCancel).await;
    a.attempt(PairingStatus::Failed).await;
    assert_eq!(a.fails(Request::PairConfirm).await, ErrorCode::NotFound);
    assert!(!a.trusts(&b) && !b.trusts(&a));
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_device_ends_its_pairing() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let (address, policy) = (b.address().parse().unwrap(), TrustPolicy::AcceptAnyP256);
    let connection = stranger.endpoint.connect(address, &stranger.key, "s", policy, ALPN_PAIR).await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    let (mode, sas) = (pair_mode::SAS_NUMERIC, sas_commitment(&[7; 32]));
    let hello = PairHello { proto_major: PROTO_MAJOR, proto_minor: PROTO_MINOR, mode, device_name: "s".into(), sas };
    send.write_all(&WireFrame::PairHello(hello).encode().unwrap()).await.unwrap();
    read_envelope(&mut recv, MAX_CONTROL_FRAME_BYTES).await.unwrap().unwrap();
    let proof = PairProof { one_time_token: [0; 16], accepted: true, sas_reveal: [7; 32] };
    send.write_all(&WireFrame::PairProof(proof).encode().unwrap()).await.unwrap();
    b.answer(&b.approval().await.id, true).await;
    b.attempt(PairingStatus::Waiting).await;

    let link = stranger.connect(&b).await;
    link.send_offer(offer(1)).unwrap();
    let id = b.approval().await.id;
    b.call(Request::Answer { id, accept: false, block: true }).await;
    connection.close(0u32.into(), b"paired");
    b.pairing_is_over().await;
    assert!(b.own_devices().is_empty());
}

/// The same, with the blocked device being the one that answers. It takes its time to say yes.
#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_device_that_was_asked_ends_the_pairing() {
    let (a, stranger) = (node("a").await, Stranger::new());
    let port = stranger.endpoint.local_addr().unwrap().port();
    a.call(Request::PairRequest { to: format!("127.0.0.1:{port}") }).await;
    let connection = stranger.endpoint.accept().await.unwrap().await.unwrap();
    let (mut send, mut recv) = connection.accept_bi().await.unwrap();
    let hello = read_envelope(&mut recv, MAX_CONTROL_FRAME_BYTES).await.unwrap().unwrap();
    send.write_all(&WireFrame::decode(hello).unwrap().encode().unwrap()).await.unwrap();
    a.attempt(PairingStatus::Comparing).await;
    a.call(Request::PairConfirm).await;

    let link = stranger.connect(&a).await;
    link.send_offer(offer(1)).unwrap();
    let id = a.approval().await.id;
    a.call(Request::Answer { id, accept: false, block: true }).await;
    let yes = PairConfirm { accepted: true, roster_update: None, presence_key: None };
    send.write_all(&WireFrame::PairConfirm(yes).encode().unwrap()).await.unwrap();
    a.pairing_is_over().await;
    assert_eq!(a.own_devices(), []);
}

/// Own devices are accepted without a question. A stolen one must not use that to come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_cannot_undo_its_removal_by_pairing() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    b.call(Request::PairOpen).await;
    a.call(Request::PairRequest { to: b.address() }).await;
    a.attempt(PairingStatus::Comparing).await;
    b.attempt(PairingStatus::Waiting).await;
    b.call(Request::RemoveDevice { id: a.id() }).await;
    a.call(Request::PairConfirm).await;
    b.pairing_is_over().await;
    assert!(!b.trusts(&a));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_a_stranger_until_paired_again() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    b.call(Request::RemoveDevice { id: a.id() }).await;
    assert!(!b.trusts(&a));
    a.send(&b.id(), &[a.file("f", b"1")]).await;
    b.approval().await;
    pair(&a, &b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_to_a_device_that_was_removed_elsewhere() {
    let (a, b, c) = (node("a").await, node("b").await, node("c").await);
    pair(&a, &b).await;
    pair(&c, &b).await;
    a.send(&c.address(), &[a.file("f", b"1")]).await;
    c.answer(&c.approval().await.id, true).await;
    a.transfer(Status::Completed).await;
    b.send(&a.id(), &[b.file("f", b"1")]).await;
    a.until("the third device", |s| s.devices.iter().any(|d| d.trusted && d.name == "c").then_some(())).await;

    let b_id = b.id();
    b.engine.shutdown().await;
    let waiting = a.send(&b_id, &[a.file("secret", b"2")]).await;
    c.call(Request::RemoveDevice { id: b_id.clone() }).await;
    c.send(&format!("{}@{}", a.id(), a.address()), &[c.file("news", b"3")]).await;
    a.until("the removal", |s| (!s.devices.iter().any(|d| d.id == b_id)).then_some(())).await;
    let over = |s: &Snapshot| s.transfers.iter().find(|t| t.id == waiting && t.status.is_over()).cloned();
    assert_eq!(a.until("the transfer to end", over).await.status, Status::Cancelled);
    assert_eq!(a.fails(Request::RetryTransfer { id: waiting }).await, ErrorCode::NotFound);
}

/// Answers a pairing request with a list of devices that is fine and a key that is not.
#[tokio::test(flavor = "multi_thread")]
async fn failed_pairing_leaves_no_trust_behind() {
    let (a, rogue) = (node("a").await, Stranger::new());
    let port = rogue.endpoint.local_addr().unwrap().port();
    a.call(Request::PairRequest { to: format!("127.0.0.1:{port}") }).await;
    let connection = rogue.endpoint.accept().await.unwrap().await.unwrap();
    let (mut send, mut recv) = connection.accept_bi().await.unwrap();
    let mut next = async || {
        let raw = read_envelope(&mut recv, MAX_CONTROL_FRAME_BYTES).await.unwrap().unwrap();
        WireFrame::decode(raw).unwrap()
    };
    let hello = next().await;
    send.write_all(&hello.encode().unwrap()).await.unwrap();
    next().await;
    let roster = FleetRoster::init_new(&rogue.key, "rogue".into()).unwrap();
    let mut presence_key = roster.current_presence_key_wire();
    presence_key.signature[8] ^= 1;
    let (roster_update, presence_key) = (Some(roster.to_wire_update()), Some(presence_key));
    let confirm = WireFrame::PairConfirm(PairConfirm { accepted: true, roster_update, presence_key });
    send.write_all(&confirm.encode().unwrap()).await.unwrap();
    a.attempt(PairingStatus::Comparing).await;
    a.call(Request::PairConfirm).await;
    a.attempt(PairingStatus::Failed).await;
    assert_eq!(a.own_devices(), []);
    drop(connection);
}

/// Their codes could be made to match by somebody in between, so none is shown.
#[tokio::test(flavor = "multi_thread")]
async fn versions_without_safe_codes_get_none() {
    let (a, old) = (node("a").await, Stranger::new());
    // An offer still works, but says that there is nothing to compare.
    let (address, policy) = (a.address().parse().unwrap(), TrustPolicy::AcceptAnyP256);
    let connection = old.endpoint.connect(address, &old.key, "old", policy, ALPN_TRANSFER).await.unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    let hello =
        Hello { proto_major: 1, proto_minor: 0, caps: 0, link_id: [1; 16], device_name: "old".into(), sas: [0; 32] };
    for frame in [WireFrame::Hello(hello), WireFrame::SessionOffer(offer(1))] {
        send.write_all(&frame.encode().unwrap()).await.unwrap();
    }
    assert_eq!(a.approval().await.code, "");

    // Pairing by code does not.
    let port = old.endpoint.local_addr().unwrap().port();
    a.call(Request::PairRequest { to: format!("127.0.0.1:{port}") }).await;
    let connection = old.endpoint.accept().await.unwrap().await.unwrap();
    let (mut send, mut recv) = connection.accept_bi().await.unwrap();
    let raw = read_envelope(&mut recv, MAX_CONTROL_FRAME_BYTES).await.unwrap().unwrap();
    let WireFrame::PairHello(hello) = WireFrame::decode(raw).unwrap() else { panic!("no greeting") };
    let reply = WireFrame::PairHello(PairHello { sas: [0; 32], ..hello });
    send.write_all(&reply.encode().unwrap()).await.unwrap();
    assert_eq!(a.attempt(PairingStatus::Failed).await.error.unwrap().code, ErrorCode::VersionMismatch);
}

/// A crash after everything arrived, but before the sender was told.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_crash_left_unfinished_is_not_stored_twice() {
    let (b, stranger, never) = (node("b").await, Stranger::new(), cancellation().1);
    let file = [b.file("source/x", b"1")];
    let files = OutgoingTransfer::files([1; 16], &file, false).unwrap();
    let root = files.manifest_root().unwrap();
    let link = stranger.connect(&b).await;
    link.send_offer(SessionOffer { manifest_root: root, top_level_names: vec!["x".into()], ..offer(1) }).unwrap();
    b.answer(&b.approval().await.id, true).await;
    assert!(is_accepted(&link).await);
    drop(link);
    let failed = b.transfer(Status::Failed).await;
    // Everything had arrived, and the crash came while it was put in its place. By then, the user
    // had picked another folder.
    let staging = b.received(&format!("{STAGING_DIR_PREFIX}{}", failed.id));
    assert_eq!(fs::read(staging.join("manifest")).unwrap(), root);
    fs::write(staging.join("payload/x"), "1").unwrap();
    fs::write(staging.join("commit.json"), r#"{"top_level":["x"],"committed_entries":1}"#).unwrap();
    b.call(Request::SetReceiveDir { path: b.home.path().join("elsewhere") }).await;

    let b = b.restart("b").await;
    assert_eq!(b.transfer(Status::Completed).await.saved, [b.received("x")]);
    let b = b.restart("b").await;
    assert_eq!(stranger.send(&b, [1; 16], &file, &never).await, Ok(1), "without asking again");
    assert_eq!(received_all(&b), ["x"]);
    assert_eq!(fs::read_dir(b.home.path().join("elsewhere")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_while_files_are_stored_waits_for_them() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let (folder, never, progress) = (many_files(&b), cancellation().1, watch::Sender::default());
    let link = stranger.connect(&b).await;
    let files = Arc::new(OutgoingTransfer::files([1; 16], &folder, false).unwrap());
    // The connection ends with the engine.
    let (_, b) = tokio::join!(send_transfer(&link, files, &progress, &never), async {
        b.answer(&b.approval().await.id, true).await;
        b.until_storing().await;
        b.restart("b").await
    });
    assert_eq!(b.snapshot().transfers[0].status, Status::Completed);
    assert_eq!(stranger.send(&b, [1; 16], &folder, &never).await, Ok(4001));
    assert_eq!(received_all(&b), ["source"]);
}

/// It is all there, only not in its place yet.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn what_could_not_be_put_in_its_place_is_with_the_next_attempt() {
    use std::os::unix::fs::PermissionsExt;
    let (b, stranger, never) = (node("b").await, Stranger::new(), cancellation().1);
    let (files, received) = (many_files(&b), b.home.path().join("received"));
    let allow = |mode| fs::set_permissions(&received, fs::Permissions::from_mode(mode)).unwrap();
    let (sent, ()) = tokio::join!(stranger.send(&b, [1; 16], &files, &never), async {
        b.answer(&b.approval().await.id, true).await;
        b.until_arriving().await;
        allow(0o500);
    });
    assert!(sent.is_err());
    let failed = b.transfer(Status::Failed).await;
    assert_eq!(failed.error.unwrap().code, ErrorCode::StorageFailed);
    allow(0o700);
    assert_eq!(stranger.send(&b, [1; 16], &files, &never).await, Ok(4001));
    let stored = b.transfer(Status::Completed).await;
    assert_eq!((stored.entries_done, stored.saved.len(), received_all(&b)), (4001, 1, vec!["source".into()]));
}

/// The answer of `b` to an offer.
async fn is_accepted(link: &PeerLink) -> bool {
    match link.recv().await.unwrap() {
        WireFrame::SessionVerdict(verdict) => verdict.code == verdict_code::ACCEPTED,
        other => panic!("expected a verdict, got {other:?}"),
    }
}

/// So many that putting them in their place takes a moment.
fn many_files(node: &Node) -> [PathBuf; 1] {
    let files: Vec<_> = (0..4000).map(|i| node.file(&format!("source/{i}"), b"x")).collect();
    [files[0].parent().unwrap().to_owned()]
}

fn received_all(node: &Node) -> Vec<String> {
    let listing = fs::read_dir(node.home.path().join("received"));
    listing.into_iter().flatten().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_invitation_replaces_the_last_result() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    b.call(Request::PairOpen).await;
    let pairing = b.snapshot().pairing;
    assert!(pairing.invitation.is_some() && pairing.attempt.is_none(), "{pairing:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_of_two_groups_learn_of_each_other() {
    let (a, b, c) = (node("a").await, node("b").await, node("c").await);
    pair(&a, &b).await;
    pair(&c, &b).await;
    assert!(c.trusts(&a), "the new device learns of the others at once");
    // `a` learns of `c` with the next connection from `b`.
    b.send(&a.id(), &[b.file("f", b"1")]).await;
    a.until("the new device", |s| s.devices.iter().any(|d| d.trusted && d.name == "c").then_some(())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_need_consent() {
    let (a, b) = (node("a").await, node("b").await);
    let setup = a.file("setup.exe", b"MZ");
    a.send(&b.address(), std::slice::from_ref(&setup)).await;
    let request = b.approval().await;
    assert_eq!((request.kind, &*request.peer_name, request.has_executable), (ApprovalKind::Files, "a", true));
    assert_eq!(request.items, ["setup.exe"]);
    assert_eq!(a.transfer(Status::Waiting).await.code, Some(request.code));
    b.answer(&request.id, false).await;
    assert_eq!(a.transfer(Status::Failed).await.error.unwrap().code, ErrorCode::Declined);
    assert!(!b.received("setup.exe").exists() && b.snapshot().transfers.is_empty());

    // The sender changes their mind while the question is open.
    let id = a.send(&b.address(), std::slice::from_ref(&setup)).await;
    b.approval().await;
    a.call(Request::CancelTransfer { id: id.clone() }).await;
    b.until("the question to go away", |s| s.approvals.is_empty().then_some(())).await;
    a.transfer(Status::Cancelled).await;

    a.call(Request::RetryTransfer { id }).await;
    b.answer(&b.approval().await.id, true).await;
    a.transfer(Status::Completed).await;
    assert_eq!(fs::read(b.received("setup.exe")).unwrap(), b"MZ");
    assert_eq!(a.snapshot().transfers.len(), 1);

    a.send(&b.address(), &[a.file("more", b"1")]).await;
    let id = b.approval().await.id;
    b.call(Request::Answer { id, accept: false, block: true }).await;
    a.transfer(Status::Failed).await;
    a.call(Request::SendText { to: b.address(), text: "let me in".into() }).await;
    let blocked = |s: &Snapshot| Some(s.transfers[0].error.as_ref()?.code);
    assert_eq!(a.until("the block", blocked).await, ErrorCode::Blocked);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crowd_of_strangers_cannot_bury_the_user_in_questions() {
    let b = node("b").await;
    let mut crowd = Vec::new();
    for i in 0..12 {
        let a = node(&format!("a{i}")).await;
        a.call(Request::SendText { to: b.address(), text: "hi".into() }).await;
        crowd.push(a);
    }
    for a in &crowd {
        let settled = |s: &Snapshot| {
            let transfer = &s.transfers[0];
            (transfer.status == Status::Waiting || transfer.status == Status::Failed).then_some(())
        };
        a.until("an answer", settled).await;
    }
    b.until("the questions", |s| (s.approvals.len() == 8).then_some(())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_connection_asks_once() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let link = stranger.connect(&b).await;
    link.send_offer(offer(1)).unwrap();
    b.approval().await;
    let withdraw = Cancel { transfer_id: [1; 16], reason: cancel_reason::USER_CANCELLED };
    link.send(&WireFrame::Cancel(withdraw)).unwrap();
    b.until("the question to go away", |s| s.approvals.is_empty().then_some(())).await;
    let _ = link.send_offer(offer(2));
    let ended = tokio::time::timeout(Duration::from_secs(10), async { while link.recv().await.is_ok() {} });
    ended.await.expect("the connection ends");
    assert!(b.snapshot().approvals.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn consent_ends_with_the_transfer() {
    let (b, stranger, never) = (node("b").await, Stranger::new(), cancellation().1);
    let file = [b.file("source/x", b"1")];
    let (sent, ()) = tokio::join!(stranger.send(&b, [1; 16], &file, &never), async {
        b.answer(&b.approval().await.id, true).await;
    });
    assert_eq!(sent, Ok(1));
    b.transfer(Status::Completed).await;
    b.call(Request::ClearTransfers).await;
    let (sent, ()) = tokio::join!(stranger.send(&b, [1; 16], &file, &never), async {
        b.answer(&b.approval().await.id, false).await;
    });
    assert!(sent.is_err());
    assert_eq!(fs::read_dir(b.home.path().join("received")).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn consent_is_for_what_was_shown() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let photo = SessionOffer { top_level_names: vec!["photo.jpg".into()], ..offer(1) };
    let link = stranger.connect(&b).await;
    link.send_offer(photo.clone()).unwrap();
    b.answer(&b.approval().await.id, true).await;
    assert!(is_accepted(&link).await);
    drop(link);

    let link = stranger.connect(&b).await;
    link.send_offer(photo.clone()).unwrap();
    assert!(is_accepted(&link).await, "the same again needs no new answer");
    drop(link);

    // Same id and contents, but now it says what they are.
    let link = stranger.connect(&b).await;
    link.send_offer(SessionOffer { top_level_names: vec!["photo.command".into()], ..photo.clone() }).unwrap();
    let request = b.approval().await;
    assert!(request.has_executable);
    b.call(Request::Answer { id: request.id, accept: false, block: true }).await;
    assert!(!is_accepted(&link).await);

    let link = stranger.connect(&b).await;
    link.send_offer(photo).unwrap();
    assert!(!is_accepted(&link).await, "blocked devices lose what they were allowed");
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_device_stops_what_it_sends() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let (first, second) = (stranger.connect(&b).await, stranger.connect(&b).await);
    first.send_offer(offer(1)).unwrap();
    b.answer(&b.approval().await.id, true).await;
    assert!(is_accepted(&first).await);
    second.send_offer(offer(2)).unwrap();
    b.call(Request::Answer { id: b.approval().await.id, accept: false, block: true }).await;
    assert!(matches!(first.recv().await.unwrap(), WireFrame::Cancel(_)));
    b.transfer(Status::Cancelled).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_device_answers_all_its_questions() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let links = [stranger.connect(&b).await, stranger.connect(&b).await];
    for (id, link) in (1..).zip(&links) {
        link.send_offer(offer(id)).unwrap();
    }
    let first = b.until("both questions", |s| (s.approvals.len() == 2).then(|| s.approvals[0].id.clone())).await;
    b.call(Request::Answer { id: first, accept: false, block: true }).await;
    assert!(b.snapshot().approvals.is_empty());
    for link in &links {
        assert!(!is_accepted(link).await);
    }
}

/// As if the power had failed in the middle.
/// Windows does not let anybody copy a database in use.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_that_a_crash_ended_says_so() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let link = stranger.connect(&b).await;
    link.send_offer(offer(1)).unwrap();
    b.answer(&b.approval().await.id, true).await;
    assert!(is_accepted(&link).await);
    assert_eq!(b.until("the transfer", |s| s.transfers.first().map(|t| t.status)).await, Status::Transferring);
    for attempt in 0.. {
        let after = TempDir::new().unwrap();
        fs::create_dir(after.path().join("data")).unwrap();
        for file in fs::read_dir(b.home.path().join("data")).unwrap().map(Result::unwrap) {
            if file.file_type().unwrap().is_file() {
                fs::copy(file.path(), after.path().join("data").join(file.file_name())).unwrap();
            }
        }
        let engine = Engine::start(config(after.path(), "b", 0)).await.unwrap();
        if let Some(transfer) = engine.snapshot().transfers.first() {
            let reason = transfer.error.as_ref().map(|err| err.code);
            assert_eq!((transfer.status, reason), (Status::Failed, Some(ErrorCode::ConnectionLost)));
            break;
        }
        // It is stored while the first data comes in.
        assert!(attempt < 100, "nothing was stored");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tidying_the_list_keeps_what_an_own_device_will_continue() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    a.send(&b.id(), &many_files(&a)).await;
    b.until_arriving().await;
    a.engine.clone().shutdown().await;
    b.transfer(Status::Failed).await;
    b.call(Request::ClearTransfers).await;
    assert_eq!(b.snapshot().transfers, []);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(received_all(&b).len(), 1);
}

/// The sender may have lost the connection and be back, before this side notices.
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_that_was_cancelled_does_not_go_on_with_the_next_connection() {
    let (b, stranger) = (node("b").await, Stranger::new());
    // Strangers may not connect much more often.
    for round in 0..9u8 {
        let link = stranger.connect(&b).await;
        link.send_offer(offer(round)).unwrap();
        b.answer(&b.approval().await.id, true).await;
        assert!(is_accepted(&link).await);
        let id = b.until("the transfer", |s| Some(s.transfers.first()?.id.clone())).await;
        let next = stranger.connect(&b).await;
        next.send_offer(offer(round)).unwrap();
        // Timers are not that precise.
        let start = Instant::now();
        while start.elapsed() < Duration::from_micros(u64::from(round) * 200) {
            tokio::task::yield_now().await;
        }
        // It may be between the two connections right now.
        while b.engine.call(Request::CancelTransfer { id: id.clone() }).await.is_err() {
            tokio::task::yield_now().await;
        }
        b.transfer(Status::Cancelled).await;
        drop((link, next));
        b.until("questions to go away", |s| s.approvals.is_empty().then_some(())).await;
        assert_eq!(b.snapshot().transfers[0].status, Status::Cancelled, "round {round}");
        b.call(Request::ClearTransfers).await;
        let empty = async {
            while !received_all(&b).is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), empty).await.expect("nothing is left of it");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dismissing_a_failed_transfer_deletes_what_arrived() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let link = stranger.connect(&b).await;
    link.send_offer(offer(1)).unwrap();
    b.answer(&b.approval().await.id, true).await;
    assert!(is_accepted(&link).await);
    drop(link);
    let failed = b.transfer(Status::Failed).await;
    assert_eq!(received_all(&b).len(), 1);
    b.call(Request::DismissTransfer { id: failed.id }).await;
    let gone = async {
        while !received_all(&b).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone).await.expect("nothing stays hidden in the folder");
    // The user has dealt with it, so it would be a new question.
    let link = stranger.connect(&b).await;
    link.send_offer(offer(1)).unwrap();
    b.approval().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_that_wait_for_the_user_have_a_limit() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    for i in 0..4 {
        a.call(Request::SendText { to: b.id(), text: i.to_string().repeat(3 << 20) }).await;
        a.transfer(Status::Completed).await;
    }
    b.until("the last message", |s| s.texts.first().filter(|t| t.text.starts_with('3')).map(drop)).await;
    let kept: usize = b.snapshot().texts.iter().map(|text| text.text.len()).sum();
    assert!(kept <= 8 << 20, "{kept}");

    let id = b.snapshot().texts[0].id.clone();
    b.call(Request::DismissText { id: id.clone() }).await;
    assert!(b.snapshot().texts.iter().all(|text| text.id != id));
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_arrive_but_never_touch_the_disk() {
    let (a, b) = (node("a").await, node("b").await);
    a.call(Request::SendText { to: b.address(), text: "the password is 你好-42".into() }).await;
    let request = b.approval().await;
    assert_eq!((request.kind, request.text.as_deref()), (ApprovalKind::Text, Some("the password is 你好-42")));
    b.answer(&request.id, true).await;
    a.transfer(Status::Completed).await;
    let text = b.until("the message", |s| s.texts.first().cloned()).await;
    assert_eq!((&*text.text, &*text.peer_name), ("the password is 你好-42", "a"));
    b.transfer(Status::Completed).await;
    for node in [a, b] {
        // Windows does not let anybody read a database in use.
        node.engine.shutdown().await;
        for entry in fs::read_dir(node.home.path().join("data")).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(8).any(|window| window == b"password"));
        }
        assert!(!node.home.path().join("received").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_wait_for_an_own_device_even_across_restarts() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    let (b_id, port, home) = (b.id(), b.snapshot().this_device.port, b.home);
    b.engine.shutdown().await;

    let id = a.send(&b_id, &[a.file("later.txt", b"patience")]).await;
    let waiting = |s: &Snapshot| {
        let transfer = &s.transfers[0];
        let code = transfer.error.as_ref()?.code;
        (transfer.status == Status::Queued).then_some(code)
    };
    assert_eq!(a.until("the transfer to wait", waiting).await, ErrorCode::Unreachable);
    // Sending the same again must not queue it twice.
    assert_eq!(a.send(&b_id, &[a.home.path().join("files/later.txt")]).await, id);
    let a = a.restart("a").await;
    a.until("the transfer to wait again", waiting).await;

    let b = Node { engine: Engine::start(config(home.path(), "b", port)).await.unwrap(), home };
    a.transfer(Status::Completed).await;
    assert_eq!(fs::read(b.received("later.txt")).unwrap(), b"patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_own_device_can_be_named_with_its_address() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    // Back at an address that nothing tells the other device about.
    b.engine.shutdown().await;
    let Node { home, .. } = b;
    let b = Node { engine: Engine::start(config(home.path(), "b", 0)).await.unwrap(), home };
    let file = a.file("x.txt", b"x");
    a.send(&format!("{}@{}", b.id(), b.address()), std::slice::from_ref(&file)).await;
    a.transfer(Status::Completed).await;
    assert_eq!(fs::read(b.received("x.txt")).unwrap(), b"x");
    let stranger = format!("{}@{}", a.id(), b.address());
    let request = Request::Send { to: stranger, paths: vec![file], follow_symlinks: false };
    assert_eq!(a.fails(request).await, ErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_for_one_device_are_never_offered_to_another() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    let (b_id, port) = (b.id(), b.snapshot().this_device.port);
    b.engine.shutdown().await;
    // Another device takes over the address.
    let home = TempDir::new().unwrap();
    let c = Node { engine: Engine::start(config(home.path(), "c", port)).await.unwrap(), home };
    assert_eq!(c.snapshot().this_device.port, port);

    let secret = a.file("secret.txt", b"for b only");
    a.send(&b_id, std::slice::from_ref(&secret)).await;
    let waiting = |s: &Snapshot| Some(s.transfers[0].error.as_ref()?.code);
    assert_eq!(a.until("the transfer to wait", waiting).await, ErrorCode::IdentityMismatch);
    assert!(c.snapshot().approvals.is_empty() && c.snapshot().transfers.is_empty());
    let nobody = Request::Send { to: "09".repeat(32), paths: vec![secret], follow_symlinks: false };
    assert_eq!(a.fails(nobody).await, ErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_can_be_stopped_on_either_side_and_repeated() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    let big = a.file("big.bin", &vec![7; 64 << 20]);
    let id = a.send(&b.id(), &[big]).await;
    let running = b.until("data", |s| s.transfers.first().cloned().filter(|t| t.bytes_done > 0)).await;
    b.call(Request::CancelTransfer { id: running.id }).await;
    b.transfer(Status::Cancelled).await;
    assert_eq!(a.transfer(Status::Failed).await.error.unwrap().code, ErrorCode::CancelledByPeer);

    a.call(Request::RetryTransfer { id: id.clone() }).await;
    a.until("data", |s| (s.transfers[0].bytes_done > 0).then_some(())).await;
    a.call(Request::CancelTransfer { id: id.clone() }).await;
    a.transfer(Status::Cancelled).await;
    assert_eq!(b.transfer(Status::Failed).await.error.unwrap().code, ErrorCode::CancelledByPeer);
    let left: Vec<_> = fs::read_dir(b.home.path().join("received")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");

    a.call(Request::RetryTransfer { id: id.clone() }).await;
    a.transfer(Status::Completed).await;
    assert_eq!(fs::metadata(b.received("big.bin")).unwrap().len(), 64 << 20);
    a.call(Request::DismissTransfer { id }).await;
    b.call(Request::ClearTransfers).await;
    assert!(a.snapshot().transfers.is_empty() && b.snapshot().transfers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_transfer_is_stored_once() {
    let b = node("b").await;
    let source = TempDir::new().unwrap();
    fs::write(source.path().join("once.txt"), b"once").unwrap();
    let (stranger, never) = (Stranger::new(), cancellation().1);
    let files = [source.path().join("once.txt")];
    let (first, ()) = tokio::join!(stranger.send(&b, [5; 16], &files, &never), async {
        b.answer(&b.approval().await.id, true).await;
    });
    b.transfer(Status::Completed).await;
    // The sender did not hear that it worked and tries again.
    let second = stranger.send(&b, [5; 16], &files, &never).await;
    assert_eq!((first, second), (Ok(1), Ok(1)));
    assert_eq!(fs::read_dir(b.home.path().join("received")).unwrap().count(), 1);
    assert_eq!(b.snapshot().transfers.len(), 1);
}

/// The sender starts over while the receiver moves the files into place, which cannot be stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_repeated_while_it_is_stored_is_stored_once() {
    let (b, stranger) = (node("b").await, Stranger::new());
    let folder = many_files(&b);
    let (give_up, given_up) = cancellation();
    let _ = tokio::join!(stranger.send(&b, [1; 16], &folder, &given_up), async {
        b.answer(&b.approval().await.id, true).await;
        b.until_storing().await;
        give_up.cancel(cancel_reason::PROCESS_EXIT);
    });
    let again = stranger.send(&b, [1; 16], &folder, &cancellation().1).await;
    assert_eq!(again, Ok(4001));
    assert_eq!(fs::read_dir(b.home.path().join("received")).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_request_twice_at_once_sends_once() {
    let a = node("a").await;
    let nobody = Stranger::new();
    let to = format!("127.0.0.1:{}", nobody.endpoint.local_addr().unwrap().port());
    for round in 0..30 {
        let request =
            Request::Send { to: to.clone(), paths: vec![a.file(&round.to_string(), b"1")], follow_symlinks: false };
        let calls = [0; 4].map(|_| {
            let (engine, request) = (a.engine.clone(), request.clone());
            tokio::spawn(async move { engine.call(request).await.unwrap()["id"].clone() })
        });
        let mut ids = Vec::new();
        for call in calls {
            ids.push(call.await.unwrap());
        }
        ids.dedup();
        assert_eq!((ids.len(), a.snapshot().transfers.len()), (1, round + 1), "{ids:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn repeating_a_transfer_twice_at_once_sends_once() {
    let (a, nobody) = (node("a").await, Stranger::new());
    let to = format!("127.0.0.1:{}", nobody.endpoint.local_addr().unwrap().port());
    let id = a.send(&to, &[a.file("f", b"1")]).await;
    for _ in 0..30 {
        a.call(Request::CancelTransfer { id: id.clone() }).await;
        a.transfer(Status::Cancelled).await;
        let calls = [0; 4].map(|_| {
            let (engine, request) = (a.engine.clone(), Request::RetryTransfer { id: id.clone() });
            tokio::spawn(async move { engine.call(request).await.is_ok() })
        });
        let mut started = 0;
        for call in calls {
            started += u32::from(call.await.unwrap());
        }
        assert_eq!(started, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_after_the_end_starts_nothing() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    let (b_id, late, file) = (b.id(), a.engine.clone(), a.file("f", b"1"));
    b.engine.shutdown().await;
    a.engine.shutdown().await;
    let _ = late.call(Request::Send { to: b_id, paths: vec![file], follow_symlinks: false }).await;
    let released = async {
        while Arc::strong_count(&late) > 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), released).await.expect("nothing keeps the engine alive");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_last_and_reach_the_other_devices() {
    let (a, b) = (node("a").await, node("b").await);
    pair(&a, &b).await;
    let folder = a.home.path().join("elsewhere");
    a.call(Request::SetReceiveDir { path: folder.clone() }).await;
    a.call(Request::SetName { name: " Studio\u{202e}\n ".into() }).await;
    assert_eq!(a.fails(Request::SetName { name: "\u{200b}".into() }).await, ErrorCode::InvalidRequest);
    assert_eq!(a.fails(Request::SetReceiveDir { path: "relative".into() }).await, ErrorCode::InvalidRequest);
    let a = a.restart("a").await;
    let device = a.snapshot().this_device;
    assert_eq!((&*device.name, &device.receive_dir), ("Studio", &folder));
    a.send(&b.id(), &[a.file("f", b"1")]).await;
    a.transfer(Status::Completed).await;
    assert_eq!(b.own_devices()[0].name, "Studio");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_for_developers_names_nothing() {
    let (a, b) = (node("Alices-Mac").await, node("Bobs-Phone").await);
    pair(&a, &b).await;
    a.send(&b.id(), &[a.file("divorce.pdf", b"private")]).await;
    a.transfer(Status::Completed).await;
    let path = a.home.path().join("report.json");
    // The log is written just after everybody can see the result.
    let report = loop {
        a.call(Request::ExportDiagnostics { path: path.clone() }).await;
        let report = fs::read_to_string(&path).unwrap();
        if report.contains("\"sent\"") {
            break report;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(report.contains("completed"));
    for secret in ["Alice", "Bob", "divorce", "private", a.home.path().to_str().unwrap(), &a.id(), &b.id()] {
        assert!(!report.contains(secret), "{secret} in {report}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_are_explained() {
    let a = node("a").await;
    let send = |to: &str, path: PathBuf| Request::Send { to: to.into(), paths: vec![path], follow_symlinks: false };
    assert_eq!(a.fails(send("8.8.8.8", a.file("f", b"1"))).await, ErrorCode::InvalidRequest);
    assert_eq!(a.fails(send("127.0.0.1", a.home.path().join("missing"))).await, ErrorCode::SourceUnreadable);
    assert_eq!(a.fails(Request::SendText { to: "127.0.0.1".into(), text: " ".into() }).await, ErrorCode::NothingToSend);
    let reply: Value = serde_json::from_slice(&a.engine.call_json(b"{\"method\":\"dance\"}").await).unwrap();
    assert_eq!(reply["error"]["code"], "invalid_request");
    let second = Engine::start(config(a.home.path(), "a", 0)).await;
    assert_eq!(second.err().unwrap().code, ErrorCode::AlreadyRunning);
}
