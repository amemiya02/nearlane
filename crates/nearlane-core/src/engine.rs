//! The engine's state and lifecycle.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nearlane_discovery::{Discovery, Problem};
use nearlane_identity::{DeviceKey, FleetRoster, GuestKey, SpkiHash, now_unix_ms};
use nearlane_proto::{DEFAULT_QUIC_PORT, cancel_reason};
use nearlane_storage::{DEFAULT_SPACE_RESERVE_BYTES, RecoveryReport, discard_staged, recover_staging_dirs};
use nearlane_transport::{
    CancelHandle, CancelSignal, Endpoint, Phase, TransferProgress, cancellation, local_addresses, vpn_is_active,
};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, watch};
use tracing::warn;

use crate::api::{ApiError, Direction, ErrorCode, ReceivedText, Request, Snapshot, Status, ThisDevice};
use crate::inbox::{Consent, Newcomers, PendingApproval, set_stored};
use crate::log::EventLog;
use crate::pairing::PairingState;
use crate::store::{Known, Record, Settings, Store};

/// Finished transfers kept for the user to look back at.
const MAX_FINISHED: usize = 100;
/// How long [`Request::Wait`] waits for a change.
const MAX_WAIT: Duration = Duration::from_secs(25);
/// Progress is reported at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
/// Moving many files to their place takes a while. A disk that hangs may not keep us forever.
const STORE_TIMEOUT: Duration = Duration::from_secs(60);
/// Large transfers would only slow each other down.
const MAX_PARALLEL_SENDS: usize = 4;

#[derive(Clone)]
pub struct EngineConfig {
    /// Holds the device's identity and state. Only one engine may use it at a time.
    pub data_dir: PathBuf,
    /// Used until the user picks another one.
    pub default_name: String,
    pub default_receive_dir: PathBuf,
    pub bind: SocketAddr,
    /// Whether to look for nearby devices and be found.
    pub discovery: bool,
    /// Disk space that receiving never uses up.
    pub space_reserve_bytes: u64,
}

impl EngineConfig {
    pub fn new(data_dir: PathBuf, default_name: String, default_receive_dir: PathBuf) -> Self {
        Self {
            data_dir,
            default_name,
            default_receive_dir,
            bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_QUIC_PORT),
            discovery: true,
            space_reserve_bytes: DEFAULT_SPACE_RESERVE_BYTES,
        }
    }
}

pub struct Engine {
    pub(crate) config: EngineConfig,
    pub(crate) key: Arc<DeviceKey>,
    pub(crate) guest: GuestKey,
    pub(crate) endpoint: Endpoint,
    pub(crate) discovery: Result<Discovery, Problem>,
    pub(crate) store: Store,
    pub(crate) log: EventLog,
    /// Never lock this while holding `state`.
    pub(crate) roster: Arc<RwLock<FleetRoster>>,
    pub(crate) state: Mutex<State>,
    pub(crate) newcomers: Mutex<Newcomers>,
    pub(crate) send_slots: Semaphore,
    /// Folders that may still contain something that the last run could not finish.
    pub(crate) untidied: watch::Sender<Vec<PathBuf>>,
    revision: watch::Sender<u64>,
    closing: watch::Sender<bool>,
}

#[derive(Default)]
pub(crate) struct State {
    pub settings: Settings,
    /// Oldest first.
    pub transfers: Vec<Record>,
    /// Transfers with a task working on them.
    pub running: HashMap<String, Running>,
    /// Nothing may start any more.
    closing: bool,
    pub approvals: Vec<PendingApproval>,
    /// By the id of the transfer.
    pub consents: HashMap<String, Consent>,
    pub blocked: HashSet<SpkiHash>,
    pub texts: VecDeque<ReceivedText>,
    pub pairing: PairingState,
    pub known: HashMap<SpkiHash, Known>,
    /// Counts changes of the roster, and who has seen which.
    pub roster_version: u64,
    pub synced: HashMap<SpkiHash, u64>,
}

pub(crate) struct Running {
    pub cancel: CancelHandle,
    pub progress: watch::Receiver<TransferProgress>,
}

/// What the task needs that works on a [`Running`] transfer.
pub(crate) struct Task {
    pub cancelled: CancelSignal,
    pub progress: watch::Sender<TransferProgress>,
}

impl Running {
    pub fn new() -> (Self, Task) {
        let (cancel, cancelled) = cancellation();
        let (progress, watched) = watch::channel(TransferProgress::default());
        (Self { cancel, progress: watched }, Task { cancelled, progress })
    }
}

impl State {
    pub fn record(&mut self, id: &str) -> Option<&mut Record> {
        self.transfers.iter_mut().find(|record| record.transfer.id == id)
    }

    /// Give a transfer to one task. Whoever checks something before must hold the lock meanwhile.
    pub fn start(&mut self, id: &str, running: Running) -> Result<(), ApiError> {
        if self.closing || self.running.contains_key(id) {
            return Err(ApiError::new(ErrorCode::Busy, "the transfer is running or Nearlane is closing"));
        }
        self.running.insert(id.to_owned(), running);
        Ok(())
    }

    pub fn cancel_all_with(&self, devices: &[SpkiHash]) {
        let ids: Vec<_> = devices.iter().map(SpkiHash::to_hex).collect();
        for record in self.transfers.iter().filter(|record| ids.contains(&record.transfer.peer_id)) {
            if let Some(running) = self.running.get(&record.transfer.id) {
                running.cancel.cancel(cancel_reason::USER_CANCELLED);
            }
        }
    }
}

impl Engine {
    pub async fn start(config: EngineConfig) -> Result<Arc<Self>, ApiError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let store = Store::open(&config.data_dir.join("state.redb"))?;
        let key = Arc::new(DeviceKey::load_or_create(&config.data_dir.join("identity.p256.key"))?);
        let settings = store.settings()?;
        let name = settings.device_name.clone().unwrap_or_else(|| config.default_name.clone());
        let roster = match store.roster()? {
            Some(roster) if roster.local_spki_hash == key.spki_hash() => roster,
            // A new device, or its key is gone and nobody trusts this one any more.
            _ => {
                let roster = FleetRoster::init_new(&key, name)?;
                store.save_roster(&roster)?;
                roster
            }
        };
        let roster = Arc::new(RwLock::new(roster));
        // The name in the certificate is visible to anyone who connects.
        let endpoint = Endpoint::bind(config.bind, &key, "Nearlane")?;
        let discovery = match config.discovery {
            true => Discovery::start(Arc::clone(&roster)).map_err(|err| Problem::Failed(err.to_string())),
            false => Err(Problem::Failed("turned off".into())),
        };
        let mut state = State {
            settings,
            transfers: store.transfers()?,
            blocked: store.blocked()?,
            known: store.known()?,
            roster_version: 1,
            ..State::default()
        };
        for record in &mut state.transfers {
            record.transfer.can_retry = record.source.is_some();
            if !record.transfer.status.is_over() && record.source.is_none() {
                record.transfer.status = Status::Failed;
                record.transfer.error = Some(closed());
            }
        }
        let engine = Arc::new(Self {
            log: EventLog::new(&config.data_dir),
            config,
            key,
            guest: GuestKey::default(),
            endpoint,
            discovery,
            store,
            roster,
            state: Mutex::new(state),
            newcomers: Mutex::default(),
            send_slots: Semaphore::new(MAX_PARALLEL_SENDS),
            untidied: watch::channel(Vec::new()).0,
            revision: watch::channel(now_unix_ms() as u64).0,
            closing: watch::channel(false).0,
        });
        engine.log.add("started", json!({ "port": engine.port(), "discovery": engine.discovery.is_ok() }));

        // The current folder is first, because new files wait for it.
        let mut folders = vec![engine.receive_dir()];
        for record in engine.state.lock().transfers.iter().filter(|record| record.transfer.status != Status::Completed)
        {
            folders.extend(record.folder.clone().filter(|folder| !folders.contains(folder)));
        }
        engine.untidied.send_replace(folders);
        // Reading them may take long, or make the system ask the user for permission.
        engine.spawn(|this| async move {
            let engine = Arc::clone(&this);
            let _ = tokio::task::spawn_blocking(move || engine.recover()).await;
            this.untidied.send_replace(Vec::new());
        });
        engine.spawn(Self::accept_connections);
        engine.spawn(Self::watch_devices);
        engine.resume_queued();
        Ok(engine)
    }

    /// Finish or clean up what the last run left in the folders that it received into.
    fn recover(&self) {
        let folders = self.untidied.borrow().clone();
        for folder in folders {
            let RecoveryReport { finished, resumable, failed, .. } = recover_staging_dirs(&folder);
            self.log.add("recovered", json!({ "finished": finished.len(), "resumable": resumable, "failed": failed }));
            for done in finished {
                self.change_transfer(&hex::encode(done.key), true, |record| {
                    if record.root == Some(done.manifest_id) {
                        set_stored(&mut record.transfer, done.report);
                    }
                });
            }
            self.untidied.send_modify(|left| left.retain(|other| *other != folder));
        }
    }

    /// Run a task until it ends or the engine shuts down.
    pub(crate) fn spawn<F>(self: &Arc<Self>, task: impl FnOnce(Arc<Self>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (task, mut closing) = (task(Arc::clone(self)), self.closing.subscribe());
        tokio::spawn(async move {
            tokio::select! {
                () = task => {}
                _ = closing.wait_for(|closing| *closing) => {}
            }
        });
    }

    /// Stop everything. Unfinished transfers continue at the next start, which is possible as soon
    /// as this returns and nobody else uses the engine.
    pub async fn shutdown(self: Arc<Self>) {
        {
            let mut state = self.state.lock();
            state.closing = true;
            for running in state.running.values() {
                running.cancel.cancel(cancel_reason::PROCESS_EXIT);
            }
        }
        self.wait_while(|state| !state.running.is_empty(), Duration::from_secs(2)).await;
        // Moving files to their place cannot stop half way. The next engine would do it again.
        let storing = |running: &Running| running.progress.borrow().phase == Phase::Finishing;
        self.wait_while(|state| state.running.values().any(storing), STORE_TIMEOUT).await;
        self.closing.send_replace(true);
        self.touch();
        self.endpoint.shutdown().await;
        // The tasks let go of the port and the database when they notice.
        for _ in 0..100 {
            if Arc::strong_count(&self) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn wait_while(&self, busy: impl Fn(&State) -> bool, limit: Duration) {
        let mut changes = self.changes();
        let done = async { while busy(&self.state.lock()) && changes.changed().await.is_ok() {} };
        let _ = tokio::time::timeout(limit, done).await;
    }

    /// Announce that the snapshot has changed.
    pub(crate) fn touch(&self) {
        self.revision.send_modify(|revision| *revision += 1);
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }

    /// Change the state and announce it.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.state.lock());
        self.touch();
        result
    }

    /// Handle a request in the wire format shared by all apps: `{"method", "params"}` in,
    /// `{"ok": …}` or `{"error": {"code", "detail"}}` out.
    pub async fn call_json(self: &Arc<Self>, request: &[u8]) -> Vec<u8> {
        let result = match serde_json::from_slice(request) {
            Ok(request) => self.call(request).await,
            Err(err) => Err(ApiError::invalid(err.to_string())),
        };
        let reply = match result {
            Ok(value) => json!({ "ok": value }),
            Err(err) => json!({ "error": err }),
        };
        reply.to_string().into_bytes()
    }

    pub async fn call(self: &Arc<Self>, request: Request) -> Result<Value, ApiError> {
        let done = Value::Null;
        Ok(match request {
            Request::Snapshot => json!(self.snapshot()),
            Request::Wait { revision } => {
                let (mut changes, mut closing) = (self.changes(), self.closing.subscribe());
                tokio::select! {
                    _ = changes.wait_for(|current| *current != revision) => {}
                    _ = closing.wait_for(|closing| *closing) => {}
                    () = tokio::time::sleep(MAX_WAIT) => {}
                }
                json!(self.snapshot())
            }
            Request::Send { to, paths, follow_symlinks } => {
                json!({ "id": self.send_files(&to, paths, follow_symlinks)? })
            }
            Request::SendText { to, text } => json!({ "id": self.send_text(&to, text)? }),
            Request::CancelTransfer { id } => self.cancel_transfer(&id).map(|()| done)?,
            Request::RetryTransfer { id } => self.retry_transfer(&id).map(|()| done)?,
            Request::DismissTransfer { id } => self.dismiss_transfers(Some(&id)).map(|()| done)?,
            Request::ClearTransfers => self.dismiss_transfers(None).map(|()| done)?,
            Request::DismissText { id } => {
                self.update(|state| state.texts.retain(|text| text.id != id));
                done
            }
            Request::Answer { id, accept, block } => self.answer(&id, accept, block).map(|()| done)?,
            Request::PairOpen => json!(self.open_invitation()),
            Request::PairJoin { uri } => self.join_invitation(&uri).map(|()| done)?,
            Request::PairRequest { to } => self.request_pairing(&to).map(|()| done)?,
            Request::PairConfirm => self.confirm_pairing().map(|()| done)?,
            Request::PairCancel => {
                self.cancel_pairing();
                done
            }
            Request::RemoveDevice { id } => self.remove_device(&id).map(|()| done)?,
            Request::SetName { name } => self.set_name(&name).map(|()| done)?,
            Request::SetVisibility { visibility } => {
                self.change_settings(|settings| settings.visibility = visibility)?;
                self.advertise();
                done
            }
            Request::SetReceiveDir { path } => {
                if !path.is_absolute() {
                    return Err(ApiError::invalid("the receive folder needs an absolute path"));
                }
                std::fs::create_dir_all(&path)?;
                self.change_settings(|settings| settings.receive_dir = Some(path))?;
                done
            }
            Request::ExportDiagnostics { path } => {
                self.export_diagnostics(&path)?;
                done
            }
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        let revision = *self.revision.borrow();
        let devices = self.devices();
        let state = self.state.lock();
        let mut transfers: Vec<_> = state.transfers.iter().rev().map(|record| record.transfer.clone()).collect();
        for transfer in &mut transfers {
            let Some(running) = state.running.get(&transfer.id) else { continue };
            if transfer.status == Status::Transferring {
                let progress = *running.progress.borrow();
                transfer.status = match progress.phase {
                    // Whoever receives has already agreed, or never had to.
                    Phase::WaitingForApproval if transfer.direction == Direction::Send => Status::Waiting,
                    Phase::WaitingForApproval | Phase::Transferring => Status::Transferring,
                    Phase::Finishing => Status::Finishing,
                };
                (transfer.bytes_done, transfer.entries_done) = (progress.bytes_done, progress.entries_done);
                transfer.bytes_per_sec = progress.bytes_per_sec;
            }
        }
        Snapshot {
            revision,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            this_device: ThisDevice {
                id: self.key.spki_hash().to_hex(),
                name: self.name_in(&state),
                visibility: state.settings.visibility,
                receive_dir: self.receive_dir_in(&state),
                port: self.port(),
                addresses: local_addresses(),
                vpn_active: vpn_is_active(),
                discovery_error: match &self.discovery {
                    Ok(discovery) => discovery.problem(),
                    Err(problem) => Some(problem.clone()),
                }
                .map(ApiError::from),
            },
            devices,
            approvals: state.approvals.iter().map(|pending| pending.approval.clone()).collect(),
            transfers,
            texts: state.texts.iter().cloned().collect(),
            pairing: state.pairing.view(),
        }
    }

    pub(crate) fn port(&self) -> u16 {
        self.endpoint.local_addr().map_or(0, |addr| addr.port())
    }

    fn name_in(&self, state: &State) -> String {
        state.settings.device_name.clone().unwrap_or_else(|| self.config.default_name.clone())
    }

    fn receive_dir_in(&self, state: &State) -> PathBuf {
        state.settings.receive_dir.clone().unwrap_or_else(|| self.config.default_receive_dir.clone())
    }

    pub(crate) fn name(&self) -> String {
        self.name_in(&self.state.lock())
    }

    pub(crate) fn receive_dir(&self) -> PathBuf {
        self.receive_dir_in(&self.state.lock())
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<(), ApiError> {
        // Holding the lock while writing, so that no other change gets lost.
        self.update(|state| {
            let mut settings = state.settings.clone();
            change(&mut settings);
            self.store.save_settings(&settings)?;
            state.settings = settings;
            Ok(())
        })
    }

    fn set_name(self: &Arc<Self>, name: &str) -> Result<(), ApiError> {
        let name = clean_name(name);
        if name.is_empty() {
            return Err(ApiError::invalid("a device needs a name"));
        }
        self.change_settings(|settings| settings.device_name = Some(name.clone()))?;
        self.change_roster(|roster| {
            roster.rename_local(&self.key, name);
            Ok(())
        })?;
        self.advertise();
        Ok(())
    }

    /// Announce the progress of a running transfer.
    pub(crate) fn follow(self: &Arc<Self>, mut progress: watch::Receiver<TransferProgress>) {
        self.spawn(|this| async move {
            while progress.changed().await.is_ok() {
                this.touch();
                tokio::time::sleep(PROGRESS_INTERVAL).await;
            }
        });
    }

    /// Change a transfer, and store it if that outlasts this run.
    pub(crate) fn change_transfer(&self, id: &str, store: bool, change: impl FnOnce(&mut Record)) {
        let record = self.update(|state| changed_record(state, id, change));
        if let Some(record) = record.filter(|_| store) {
            self.store_transfer(&record);
        }
    }

    /// Release a transfer together with its result, so that nobody starts it again in between.
    pub(crate) fn end_transfer(&self, id: &str, change: impl FnOnce(&mut Record)) {
        let record = self.update(|state| {
            state.running.remove(id);
            changed_record(state, id, change)
        });
        if let Some(record) = record {
            self.store_transfer(&record);
        }
    }

    pub(crate) fn store_transfer(&self, record: &Record) {
        if let Err(err) = self.store.save_transfer(record) {
            warn!("could not store a transfer: {err}");
        }
        let old = self.update(|state| {
            let current = self.receive_dir_in(state);
            // The next start only looks for leftovers in the current folder and in those of the list.
            let over = |record: &&Record| {
                record.transfer.status.is_over() && record.staged_in().is_none_or(|folder| *folder == current)
            };
            let excess = state.transfers.iter().filter(over).count().saturating_sub(MAX_FINISHED);
            let oldest = state.transfers.iter().filter(over).take(excess);
            let old: Vec<_> = oldest.map(|record| record.transfer.id.clone()).collect();
            state.transfers.retain(|record| !old.contains(&record.transfer.id));
            state.consents.retain(|id, _| !old.contains(id));
            old
        });
        if !old.is_empty()
            && let Err(err) = self.store.remove_transfers(old.iter().map(String::as_str))
        {
            warn!("could not remove old transfers: {err}");
        }
    }

    fn dismiss_transfers(self: &Arc<Self>, only: Option<&str>) -> Result<(), ApiError> {
        let mut staged = Vec::new();
        let ids: Vec<String> = self.update(|state| {
            let current = self.receive_dir_in(state);
            let running = &state.running;
            let gone = |record: &mut Record| {
                let transfer = &record.transfer;
                let wanted = only.is_none_or(|id| id == transfer.id);
                wanted && transfer.status.is_over() && !running.contains_key(&transfer.id)
            };
            let gone: Vec<_> = state.transfers.extract_if(.., gone).collect();
            for record in &gone {
                let transfer = &record.transfer;
                state.consents.remove(&transfer.id);
                // An own device that went out of reach will continue. Tidying the list must not make
                // it start from the beginning.
                let may_go_on = only.is_none() && transfer.trusted;
                if let Some(folder) = record.staged_in().filter(|folder| !may_go_on || **folder != current) {
                    // Whoever offers it again waits until the rest of it is gone.
                    let _ = state.start(&transfer.id, Running::new().0);
                    staged.push((transfer.id.clone(), folder.clone()));
                }
            }
            gone.into_iter().map(|record| record.transfer.id).collect()
        });
        if !staged.is_empty() {
            let this = Arc::clone(self);
            tokio::task::spawn_blocking(move || {
                for (id, folder) in staged {
                    discard(&folder, &id);
                    this.update(|state| state.running.remove(&id));
                }
            });
        }
        if only.is_some() && ids.is_empty() {
            return Err(ApiError::not_found("finished transfer"));
        }
        self.store.remove_transfers(ids.iter().map(String::as_str))
    }

    fn export_diagnostics(&self, path: &Path) -> Result<(), ApiError> {
        let snapshot = self.snapshot();
        let transfers = snapshot.transfers.iter().map(|t| {
            json!({
                "direction": t.direction, "kind": t.kind, "trusted": t.trusted, "status": t.status,
                "error": t.error.as_ref().map(|err| err.code), "entries": t.entries_total, "bytes": t.bytes_total,
                "rejected": t.rejected, "skipped": t.skipped, "created_at_ms": t.created_at_ms,
            })
        });
        let device = &snapshot.this_device;
        let state = json!({
            "visibility": device.visibility,
            "port": device.port,
            "interfaces": device.addresses.iter().map(|a| &a.interface).collect::<Vec<_>>(),
            "vpn_active": device.vpn_active,
            "discovery_error": device.discovery_error,
            "own_devices": snapshot.devices.iter().filter(|d| d.trusted).count(),
            "own_devices_online": snapshot.devices.iter().filter(|d| d.trusted && d.online).count(),
            "strangers_online": snapshot.devices.iter().filter(|d| !d.trusted).count(),
            "transfers": transfers.collect::<Vec<_>>(),
        });
        Ok(self.log.export(path, state)?)
    }
}

/// Delete what has arrived of a transfer that nobody wants to continue there.
pub(crate) fn discard(folder: &Path, id: &str) {
    let mut key = [0; 16];
    if hex::decode_to_slice(id, &mut key).is_ok()
        && let Err(err) = discard_staged(folder, key)
    {
        warn!("could not delete an unfinished transfer: {err}");
    }
}

/// Why a transfer ended that the last run did not finish.
pub(crate) fn closed() -> ApiError {
    ApiError::new(ErrorCode::ConnectionLost, "Nearlane was closed")
}

fn changed_record(state: &mut State, id: &str, change: impl FnOnce(&mut Record)) -> Option<Record> {
    let record = state.record(id)?;
    change(record);
    record.transfer.updated_at_ms = now_unix_ms();
    Some(record.clone())
}

/// Make a name from another device safe to show: one line, of reasonable length, without
/// characters that reorder or hide text.
pub(crate) fn clean_name(name: &str) -> String {
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let clean: String = name.chars().filter(|c| !invisible(*c)).take(64).collect();
    clean.trim().to_owned()
}
