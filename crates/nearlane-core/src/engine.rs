//! `NearlaneEngine` — Unified Core Runtime Orchestrating Discovery, Pairing, Transfers,
//! Fleet Roster Sync, Guest Approval Queue, Offline Queue, and Diagnostics.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nearlane_discovery::{
    DiscoveredPeer, DiscoveryConfig, InterfaceFilter, MdnsService, UnicastProbeCache,
    VisibilityMode, candidate_socket_addrs,
};
use nearlane_identity::{
    DeviceId, FleetMember, FleetRoster, GuestIdentityManager, IdentitySigner, KeyStorageKind,
    PairingWindow, QrPairingPayload, SoftwareIdentityKey, SpkiHash, TrustPolicy, now_unix_ms,
};
use nearlane_proto::{
    ALPN_PAIR, ALPN_TRANSFER, MAX_CONTROL_FRAME_BYTES, PairConfirm, PairHello, PairProof,
    SessionOffer, WireFrame, caps, pair_mode, read_envelope_async, verdict_code,
    write_envelope_async,
};
use nearlane_storage::recover_staging_dirs;
use nearlane_transport::{
    EndpointTuning, IncomingConnectionKind, MultiPathLink, OfferDecision, ReceiveOutcome,
    SendResult, TransferProgressEvent, TransportError, classify_incoming_connection,
    create_client_endpoint, create_server_endpoint, export_sas_code, peer_spki_from_connection,
    prepare_files_for_send, prepare_text_for_send, receive_transfer_session, send_transfer_session,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::CoreError;
use crate::diagnostics::{
    ActivePathSummary, LinkDoctorReport, RedactedRingLogger, export_diagnostics_bundle,
    run_link_doctor,
};
use crate::policy::{GUEST_OFFER_TIMEOUT, GuestGatekeeper, ReceiverPolicyConfig};
use crate::queue::{OfflineQueueItem, QueueItemStatus, SourceFileRef, now_ms};
use crate::store::{AppSettings, StateStore, TransferHistoryRecord};

/// Structured core event emitted to IPC / FFI / UI subscribers (NO localized prose §10.6).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CoreEvent {
    TransferProgress {
        transfer_id_hex: String,
        bytes_transferred: u64,
        total_bytes: u64,
        entries_completed: u64,
        total_entries: u64,
        speed_bytes_per_sec: u64,
    },
    TransferCompleted {
        transfer_id_hex: String,
        committed_entries: u64,
        rejected_total: u64,
        skipped_local: u64,
    },
    TransferFailed {
        transfer_id_hex: String,
        direction: String,
        peer_name: String,
        error: String,
    },
    TextReceived {
        transfer_id_hex: String,
        peer_name: String,
        kind: u16,
        text: String,
    },
    GuestOfferPending {
        offer_id: String,
        peer_name: String,
        peer_spki_hex: String,
        sas_code: String,
        total_entries: u64,
        total_bytes: u64,
        top_level_names: Vec<String>,
        has_executable: bool,
        #[serde(default)]
        is_pairing_request: bool,
    },
    FleetMemberAdded {
        device_name: String,
        spki_hex: String,
        introducer_spki_hex: String,
    },
    FleetMemberRevoked {
        spki_hex: String,
    },
    OfflineQueueSourceChanged {
        queue_id: String,
        path: String,
    },
}

/// Pending Guest transfer offer or incoming 1-tap SAS pairing request waiting for user approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingGuestOfferInfo {
    pub offer_id: String,
    pub peer_name: String,
    pub peer_spki_hex: String,
    pub sas_code: String,
    pub total_entries: u64,
    pub total_bytes: u64,
    pub top_level_names: Vec<String>,
    pub has_executable: bool,
    pub created_at_ms: i64,
    #[serde(default)]
    pub is_pairing_request: bool,
}

/// A recently received text or clipboard snippet retained in memory (no disk write §5.4)
/// so desktop and mobile UIs can display and copy it on demand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceivedTextItem {
    pub transfer_id_hex: String,
    pub peer_name: String,
    pub kind: String,
    pub text: String,
    pub timestamp_ms: i64,
}

/// Snapshot of an active or recently finished/failed transfer session for live UI progress and error display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveTransferInfo {
    pub transfer_id_hex: String,
    /// `"send"` or `"receive"`
    pub direction: String,
    pub peer_name: String,
    pub item_names: Vec<String>,
    /// `"connecting"` | `"waiting_approval"` | `"transferring"` | `"committing"` | `"completed"` | `"failed"` | `"cancelled"`
    pub status: String,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub entries_completed: u64,
    pub total_entries: u64,
    pub speed_bytes_per_sec: u64,
    pub error_message: Option<String>,
    pub updated_at_ms: i64,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SAS_PAIR_TIMEOUT: Duration = Duration::from_secs(90);
const FINISHED_TRANSFER_RETENTION_MS: i64 = 10 * 60 * 1000;
const MAX_TRACKED_TRANSFERS: usize = 32;

fn format_sas_display(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 6 {
        format!("{} {}", &digits[..3], &digits[3..])
    } else {
        raw.to_string()
    }
}

fn extract_short_device_id(instance_id: &str) -> Option<String> {
    let label = instance_id.split('.').next()?.trim();
    let rest = label
        .strip_prefix("nl-")
        .or_else(|| label.strip_prefix("NL-"))?;
    if rest.len() >= 8 && rest.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(rest[..8].to_ascii_lowercase())
    } else {
        None
    }
}

fn is_terminal_transfer_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

fn describe_transport_error(err: &TransportError) -> String {
    match err {
        TransportError::VerdictRejected {
            code: verdict_code::DECLINED,
            ..
        } => "Transfer declined by receiver / 对方拒绝了本次传输".into(),
        TransportError::VerdictRejected {
            code: verdict_code::INSUFFICIENT_SPACE,
            missing_bytes,
        } => format!(
            "Receiver disk space insufficient (missing {} B) / 对方磁盘空间不足",
            missing_bytes
        ),
        TransportError::VerdictRejected {
            code: verdict_code::FILE_TOO_LARGE,
            ..
        } => "File exceeds receiver filesystem limit / 文件大小超出对方文件系统上限".into(),
        TransportError::VerdictRejected {
            code: verdict_code::BUSY,
            ..
        }
        | TransportError::VerdictRejected {
            code: verdict_code::RATE_LIMITED,
            ..
        } => "Receiver is busy or rate-limited / 接收方正忙或触发限流，请稍后重试".into(),
        TransportError::VerdictRejected {
            code: verdict_code::BLOCKED,
            ..
        } => "Blocked by receiver / 已被接收方屏蔽".into(),
        TransportError::Cancelled { .. } => "Transfer cancelled / 传输已取消".into(),
        TransportError::RemoteError { detail, .. } => {
            format!("Peer error: {detail}")
        }
        TransportError::Timeout(detail) => {
            format!("Connection stalled or timed out: {detail}")
        }
        TransportError::Connection(e) => {
            format!("Connection disconnected: {e}")
        }
        TransportError::Proto(nearlane_proto::ProtoError::UnexpectedEof) => {
            "Peer closed connection unexpectedly / 对方意外断开了连接".into()
        }
        other => other.to_string(),
    }
}

struct PendingGuestEntry {
    info: PendingGuestOfferInfo,
    peer_spki: SpkiHash,
    responder: oneshot::Sender<bool>,
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub bind_ip: IpAddr,
    pub listen_port: Option<u16>,
    pub device_name: Option<String>,
    pub enable_mdns: bool,
    pub enable_keepalive: bool,
    pub space_reserve_bytes: u64,
}

impl EngineConfig {
    pub fn default_desktop() -> Self {
        let data_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("nearlane");
        Self {
            data_dir,
            bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            listen_port: None,
            device_name: None,
            enable_mdns: true,
            enable_keepalive: true,
            space_reserve_bytes: nearlane_storage::DEFAULT_SPACE_RESERVE_BYTES,
        }
    }
}

/// Main Nearlane Core Engine shared by `nearlaned` (desktop), `nearlane-ffi` (iOS/Android),
/// and integration tests.
pub struct NearlaneEngine {
    pub data_dir: PathBuf,
    pub identity: Arc<SoftwareIdentityKey>,
    pub guest_identity: Arc<GuestIdentityManager>,
    pub roster: Arc<RwLock<FleetRoster>>,
    pub settings: Arc<RwLock<AppSettings>>,
    pub policy: Arc<RwLock<ReceiverPolicyConfig>>,
    pub unicast_cache: Arc<RwLock<UnicastProbeCache>>,
    pub store: Arc<StateStore>,
    pub logger: RedactedRingLogger,
    pub endpoint: quinn::Endpoint,
    pub listen_addr: SocketAddr,
    pub discovery_cfg: Arc<RwLock<DiscoveryConfig>>,
    mdns: Option<MdnsService>,
    pairing_window: Arc<Mutex<Option<PairingWindow>>>,
    guest_gatekeeper: Arc<Mutex<GuestGatekeeper>>,
    pending_guest_offers: Arc<Mutex<HashMap<String, PendingGuestEntry>>>,
    peer_addr_spki: Arc<RwLock<HashMap<SocketAddr, SpkiHash>>>,
    recent_texts: Arc<Mutex<VecDeque<ReceivedTextItem>>>,
    transfers: Arc<Mutex<VecDeque<ActiveTransferInfo>>>,
    active_links: Arc<RwLock<HashMap<[u8; 16], Arc<MultiPathLink>>>>,
    events_tx: broadcast::Sender<CoreEvent>,
    space_reserve_bytes: u64,
}

impl NearlaneEngine {
    /// Start the engine: loads identity + `redb` store, runs crash/power-loss recovery on
    /// all delivery roots, starts QUIC server (accepting `nearlane/1` and `nearlane-pair/1`),
    /// and optionally starts L1 mDNS discovery.
    pub async fn start(cfg: EngineConfig) -> Result<Arc<Self>, CoreError> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        let logger = RedactedRingLogger::open(cfg.data_dir.join("logs"), true)?;

        let key_path = cfg.data_dir.join("identity.p256.key");
        let identity = Arc::new(SoftwareIdentityKey::load_or_create_file(&key_path)?);
        let guest_identity = Arc::new(GuestIdentityManager::new());

        let store = Arc::new(StateStore::open(&cfg.data_dir.join("state.redb"))?);
        let mut settings = store.load_settings()?;
        if let Some(name) = cfg.device_name {
            settings.device_name = name;
        }
        if let Some(port) = cfg.listen_port {
            settings.listen_port = port;
        }
        store.save_settings(&settings)?;

        let roster = match store.load_roster()? {
            Some(r) => r,
            None => {
                let r = FleetRoster::init_new(identity.as_ref(), settings.device_name.clone())?;
                store.save_roster(&r)?;
                r
            }
        };
        let roster = Arc::new(RwLock::new(roster));

        let policy = store.load_policy()?;
        // §6.1 Recovery on startup across all whitelisted delivery roots!
        // Run off the startup critical path so macOS TCC prompts (e.g. ~/Downloads) never block QUIC/mDNS/IPC boot.
        let mut recovery_roots = vec![policy.default_root.clone()];
        for dr in &policy.delivery_roots {
            if !recovery_roots.contains(&dr.path) {
                recovery_roots.push(dr.path.clone());
            }
        }
        tokio::task::spawn_blocking(move || {
            for root in recovery_roots {
                let _ = recover_staging_dirs(&root);
            }
        });
        let policy = Arc::new(RwLock::new(policy));

        let unicast_cache = Arc::new(RwLock::new(store.load_unicast_cache()?));
        let blocklist = store.load_guest_blocklist()?;
        let guest_gatekeeper = Arc::new(Mutex::new(GuestGatekeeper::new(blocklist)));

        let tuning = EndpointTuning {
            enable_keepalive: cfg.enable_keepalive,
            ..Default::default()
        };

        // Server accepts Fleet, Guest, and Pairing connections; trust level is classified per-peer SPKI!
        let bind_addr = SocketAddr::new(cfg.bind_ip, settings.listen_port);
        let endpoint = match create_server_endpoint(
            bind_addr,
            identity.clone(),
            &settings.device_name,
            TrustPolicy::AcceptAnyP256,
            vec![ALPN_TRANSFER.to_vec(), ALPN_PAIR.to_vec()],
            &tuning,
        ) {
            Ok(ep) => ep,
            Err(_) if cfg.listen_port.is_none() && settings.listen_port != 0 => {
                // Default UDP 53318 busy -> transparently fall back to ephemeral port
                let fallback_addr = SocketAddr::new(cfg.bind_ip, 0);
                create_server_endpoint(
                    fallback_addr,
                    identity.clone(),
                    &settings.device_name,
                    TrustPolicy::AcceptAnyP256,
                    vec![ALPN_TRANSFER.to_vec(), ALPN_PAIR.to_vec()],
                    &tuning,
                )?
            }
            Err(e) => return Err(e.into()),
        };
        let listen_addr = endpoint.local_addr()?;

        let discovery_cfg = Arc::new(RwLock::new(DiscoveryConfig {
            visibility: settings.visibility,
            device_name: settings.device_name.clone(),
            quic_port: listen_addr.port(),
            allow_vpn: settings.allow_vpn,
            allow_vm: settings.allow_vm,
            enable_ble_beacon: settings.enable_ble_beacon,
        }));

        let mdns = if cfg.enable_mdns {
            let instance_label = format!("nl-{}", identity.device_id().short_display());
            match MdnsService::start(
                instance_label,
                Arc::clone(&discovery_cfg),
                Arc::clone(&roster),
                Arc::clone(&guest_identity),
            ) {
                Ok(svc) => Some(svc),
                Err(e) => {
                    warn!("mDNS startup failed (falling back to unicast/manual): {e}");
                    None
                }
            }
        } else {
            None
        };

        let (events_tx, _) = broadcast::channel(256);

        let engine = Arc::new(Self {
            data_dir: cfg.data_dir,
            identity,
            guest_identity,
            roster,
            settings: Arc::new(RwLock::new(settings)),
            policy,
            unicast_cache,
            store,
            logger,
            endpoint,
            listen_addr,
            discovery_cfg,
            mdns,
            pairing_window: Arc::new(Mutex::new(None)),
            guest_gatekeeper,
            pending_guest_offers: Arc::new(Mutex::new(HashMap::new())),
            peer_addr_spki: Arc::new(RwLock::new(HashMap::new())),
            recent_texts: Arc::new(Mutex::new(VecDeque::with_capacity(32))),
            transfers: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_TRACKED_TRANSFERS))),
            active_links: Arc::new(RwLock::new(HashMap::new())),
            events_tx,
            space_reserve_bytes: cfg.space_reserve_bytes,
        });

        engine.logger.log_event(
            "info",
            "ENGINE_STARTED",
            &format!("listening on port {}", engine.listen_addr.port()),
        );

        // Spawn main QUIC accept loop
        let eng_accept = Arc::clone(&engine);
        tokio::spawn(async move {
            eng_accept.run_accept_loop().await;
        });

        Ok(engine)
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CoreEvent> {
        self.events_tx.subscribe()
    }

    pub fn device_id(&self) -> DeviceId {
        self.identity.device_id()
    }

    pub fn spki_hash(&self) -> SpkiHash {
        self.identity.spki_hash()
    }

    pub fn key_storage_kind(&self) -> KeyStorageKind {
        self.identity.storage_kind()
    }

    /// Open a 120-second QR/SAS pairing window (§5.1) and return the QR URI + remaining seconds.
    pub fn open_pairing_window(&self) -> QrPairingPayload {
        let mut hints = candidate_socket_addrs(
            self.listen_addr.port(),
            InterfaceFilter {
                allow_vpn: self.settings.read().allow_vpn,
                allow_vm: self.settings.read().allow_vm,
                include_loopback: true,
            },
        );
        if hints.is_empty() {
            hints.push(self.listen_addr);
        }
        let win = PairingWindow::open(self.spki_hash(), hints);
        let payload = win.payload.clone();
        *self.pairing_window.lock() = Some(win);
        self.logger
            .log_event("info", "PAIR_WINDOW_OPEN", "120s pairing window opened");
        payload
    }

    /// Close active pairing window early.
    pub fn close_pairing_window(&self) {
        *self.pairing_window.lock() = None;
    }

    /// Pair with another device using its scanned QR URI (`nearlane://pair?...`) over ALPN `nearlane-pair/1` (§5.1).
    pub async fn pair_via_qr(
        &self,
        qr_uri: &str,
        override_addr: Option<SocketAddr>,
    ) -> Result<FleetMember, CoreError> {
        let payload = QrPairingPayload::parse_uri(qr_uri)?;
        let target_addr = override_addr
            .or_else(|| payload.addr_hints.first().copied())
            .ok_or_else(|| CoreError::Invalid("QR payload contains no reachable address hints".into()))?;

        let tuning = EndpointTuning::default();
        let client = create_client_endpoint(
            None,
            self.identity.clone(),
            &self.settings.read().device_name,
            TrustPolicy::PinExact(payload.spki_hash),
            vec![ALPN_PAIR.to_vec()],
            &tuning,
        )?;

        let conn = client
            .connect(target_addr, "nearlane.local")
            .map_err(nearlane_transport::TransportError::Connect)?
            .await
            .map_err(nearlane_transport::TransportError::Connection)?;

        let (peer_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
        if peer_spki_hash != payload.spki_hash {
            return Err(CoreError::Invalid("peer SPKI does not match QR pin".into()));
        }

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(nearlane_transport::TransportError::Connection)?;

        let hello = PairHello {
            proto_major: nearlane_proto::PROTO_MAJOR,
            proto_minor: nearlane_proto::PROTO_MINOR,
            mode: pair_mode::QR_PINNED,
            device_name: self.settings.read().device_name.clone(),
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_HELLO,
            &hello,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let peer_hello_raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let WireFrame::PairHello(peer_hello) = WireFrame::decode(peer_hello_raw)? else {
            return Err(CoreError::Invalid("expected PairHello".into()));
        };

        // Present the 128-bit one-time token inside the pinned TLS 1.3 tunnel (§5.1)
        let proof = PairProof {
            one_time_token: payload.one_time_token,
            accepted: true,
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_PROOF,
            &proof,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let confirm_raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let WireFrame::PairConfirm(confirm) = WireFrame::decode(confirm_raw)? else {
            return Err(CoreError::Invalid("expected PairConfirm".into()));
        };
        if !confirm.accepted {
            return Err(CoreError::Invalid("pairing rejected by peer".into()));
        }

        // Absorb introducer's Fleet roster and presence key
        {
            let mut roster = self.roster.write();
            if let Some(ref ru) = confirm.roster_update {
                roster.apply_roster_update(ru, Some(peer_spki_hash))?;
            }
            if let Some(ref pk) = confirm.presence_key {
                roster.apply_presence_key_update(pk, Some(peer_spki_hash))?;
            }
            if !roster.is_trusted_member(&peer_spki_hash) {
                roster.introduce_member(
                    self.identity.as_ref(),
                    peer_spki_der.clone(),
                    peer_hello.device_name.clone(),
                )?;
            }
            self.store.save_roster(&roster)?;
        }
        self.peer_addr_spki.write().insert(target_addr, peer_spki_hash);

        let member = self
            .roster
            .read()
            .members
            .get(&peer_spki_hash)
            .cloned()
            .ok_or_else(|| CoreError::Invalid("paired member missing from roster".into()))?;
        let _ = self.events_tx.send(CoreEvent::FleetMemberAdded {
            device_name: member.device_name.clone(),
            spki_hex: member.spki_hash.to_hex(),
            introducer_spki_hex: member.introducer_spki_hash.to_hex(),
        });
        self.logger
            .log_event("info", "PAIR_SUCCESS", &format!("paired peer {}", peer_spki_hash.device_id().short_display()));

        conn.close(0u32.into(), b"paired");
        Ok(member)
    }

    /// Initiate a 1-tap interactive SAS pairing request directly to a nearby device (`pair_mode::SAS_NUMERIC`).
    ///
    /// Both endpoints compute the exact same TLS 1.3 6-digit SAS code; once the receiver taps Accept,
    /// both sides exchange permanent ECDSA P-256 Fleet identities and enable zero-prompt auto-accept transfers.
    pub async fn request_sas_pairing(&self, target_addr: SocketAddr) -> Result<FleetMember, CoreError> {
        let mut rand_id = [0u8; 8];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut rand_id);
        let tid_hex = format!("pair-{}", hex::encode(rand_id));
        let local_name = self.settings.read().device_name.clone();

        self.register_transfer(ActiveTransferInfo {
            transfer_id_hex: tid_hex.clone(),
            direction: "pair".into(),
            peer_name: target_addr.to_string(),
            item_names: vec!["正在发起配对请求…".into()],
            status: "connecting".into(),
            bytes_transferred: 0,
            total_bytes: 0,
            entries_completed: 0,
            total_entries: 1,
            speed_bytes_per_sec: 0,
            error_message: None,
            updated_at_ms: now_unix_ms(),
        });

        let fail_pair = |peer_label: &str, err_msg: String| {
            Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
                t.peer_name = peer_label.to_string();
                t.status = "failed".into();
                t.error_message = Some(err_msg);
            });
        };

        let tuning = EndpointTuning::default();
        let client = match create_client_endpoint(
            None,
            self.identity.clone(),
            &local_name,
            TrustPolicy::AcceptAnyP256,
            vec![ALPN_PAIR.to_vec()],
            &tuning,
        ) {
            Ok(c) => c,
            Err(e) => {
                fail_pair(&target_addr.to_string(), e.to_string());
                return Err(e.into());
            }
        };

        let connecting = match client
            .connect(target_addr, "nearlane.local")
            .map_err(nearlane_transport::TransportError::Connect)
        {
            Ok(c) => c,
            Err(e) => {
                fail_pair(&target_addr.to_string(), e.to_string());
                return Err(e.into());
            }
        };

        let conn = match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                let te = nearlane_transport::TransportError::Connection(e);
                fail_pair(&target_addr.to_string(), describe_transport_error(&te));
                return Err(te.into());
            }
            Err(_) => {
                let msg = format!("连接 {target_addr} 超时");
                fail_pair(&target_addr.to_string(), msg.clone());
                return Err(CoreError::Invalid(msg));
            }
        };

        let (peer_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
        if peer_spki_hash == self.identity.spki_hash() {
            let msg = "无法与本机配对".to_string();
            fail_pair(&local_name, msg.clone());
            return Err(CoreError::Invalid(msg));
        }
        let sas_code = export_sas_code(&conn).unwrap_or_else(|_| "000000".into());
        let sas_pretty = format_sas_display(&sas_code);

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(nearlane_transport::TransportError::Connection)?;

        let hello = PairHello {
            proto_major: nearlane_proto::PROTO_MAJOR,
            proto_minor: nearlane_proto::PROTO_MINOR,
            mode: pair_mode::SAS_NUMERIC,
            device_name: local_name,
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_HELLO,
            &hello,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let peer_hello_raw = tokio::time::timeout(
            CONNECT_TIMEOUT,
            read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES),
        )
        .await
        .map_err(|_| CoreError::Invalid("配对握手超时".into()))??
        .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let WireFrame::PairHello(peer_hello) = WireFrame::decode(peer_hello_raw)? else {
            return Err(CoreError::Invalid("expected PairHello".into()));
        };

        Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
            t.peer_name = peer_hello.device_name.clone();
            t.item_names = vec![format!("请在对方设备确认配对 · SAS {sas_pretty}")];
            t.status = "waiting_approval".into();
        });

        let proof = PairProof {
            one_time_token: [0u8; 16],
            accepted: true,
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_PROOF,
            &proof,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let confirm_raw = match tokio::time::timeout(
            SAS_PAIR_TIMEOUT,
            read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES),
        )
        .await
        {
            Ok(Ok(Some(raw))) => raw,
            Ok(Ok(None)) => {
                let msg = "对方已取消配对或断开连接".to_string();
                fail_pair(&peer_hello.device_name, msg.clone());
                return Err(CoreError::Invalid(msg));
            }
            Ok(Err(e)) => {
                fail_pair(&peer_hello.device_name, e.to_string());
                return Err(e.into());
            }
            Err(_) => {
                let msg = "等待对方确认配对超时（90s）".to_string();
                fail_pair(&peer_hello.device_name, msg.clone());
                return Err(CoreError::Invalid(msg));
            }
        };

        let WireFrame::PairConfirm(confirm) = WireFrame::decode(confirm_raw)? else {
            let msg = "expected PairConfirm".to_string();
            fail_pair(&peer_hello.device_name, msg.clone());
            return Err(CoreError::Invalid(msg));
        };
        if !confirm.accepted {
            let msg = "对方拒绝了配对请求".to_string();
            fail_pair(&peer_hello.device_name, msg.clone());
            return Err(CoreError::Invalid(msg));
        }

        {
            let mut roster = self.roster.write();
            if let Some(ref ru) = confirm.roster_update {
                roster.apply_roster_update(ru, Some(peer_spki_hash))?;
            }
            if let Some(ref pk) = confirm.presence_key {
                roster.apply_presence_key_update(pk, Some(peer_spki_hash))?;
            }
            if !roster.is_trusted_member(&peer_spki_hash) {
                roster.introduce_member(
                    self.identity.as_ref(),
                    peer_spki_der,
                    peer_hello.device_name.clone(),
                )?;
            }
            self.store.save_roster(&roster)?;
        }
        self.peer_addr_spki.write().insert(target_addr, peer_spki_hash);

        let member = self
            .roster
            .read()
            .members
            .get(&peer_spki_hash)
            .cloned()
            .ok_or_else(|| CoreError::Invalid("paired member missing from roster".into()))?;

        Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
            t.peer_name = member.device_name.clone();
            t.item_names = vec!["已设为自有设备（互传免确认）".into()];
            t.status = "completed".into();
            t.entries_completed = 1;
        });

        let _ = self.events_tx.send(CoreEvent::FleetMemberAdded {
            device_name: member.device_name.clone(),
            spki_hex: member.spki_hash.to_hex(),
            introducer_spki_hex: member.introducer_spki_hash.to_hex(),
        });
        self.logger.log_event(
            "info",
            "PAIR_SAS_SUCCESS",
            &format!("paired peer {} via SAS", peer_spki_hash.device_id().short_display()),
        );

        conn.close(0u32.into(), b"paired");
        Ok(member)
    }

    /// Revoke a Fleet member, rotating Fleet presence key immediately (§5.1).
    pub fn revoke_fleet_member(&self, target: SpkiHash) -> Result<(), CoreError> {
        {
            let mut roster = self.roster.write();
            roster.revoke_member(self.identity.as_ref(), target)?;
            self.store.save_roster(&roster)?;
        }
        self.peer_addr_spki.write().retain(|_, h| *h != target);
        self.unicast_cache.write().remove_peer(&target);
        let _ = self.store.save_unicast_cache(&self.unicast_cache.read());
        let _ = self.events_tx.send(CoreEvent::FleetMemberRevoked {
            spki_hex: target.to_hex(),
        });
        Ok(())
    }

    /// Update visibility mode and push change to live discovery config.
    pub fn set_visibility(&self, mode: VisibilityMode) -> Result<(), CoreError> {
        self.settings.write().visibility = mode;
        self.discovery_cfg.write().visibility = mode;
        self.store.save_settings(&self.settings.read())?;
        Ok(())
    }

    /// Override and persist the default receive directory (essential on Android/iOS sandboxes).
    pub fn set_default_receive_dir(&self, dir: PathBuf) -> Result<(), CoreError> {
        std::fs::create_dir_all(&dir)?;
        let mut pol = self.policy.write();
        pol.default_root = dir.clone();
        if let Some(entry) = pol.delivery_roots.iter_mut().find(|d| d.id == "default") {
            entry.path = dir;
        }
        self.store.save_policy(&pol)?;
        Ok(())
    }

    pub fn discovered_peers(&self) -> Vec<DiscoveredPeer> {
        let mut peers = self
            .mdns
            .as_ref()
            .map(|m| m.snapshot())
            .unwrap_or_default();

        let roster = self.roster.read();
        let addr_map = self.peer_addr_spki.read();
        let self_spki = self.identity.spki_hash();

        let mut active_by_short_id: HashMap<String, (SpkiHash, String)> = HashMap::new();
        for m in roster.active_members() {
            if m.spki_hash == self_spki {
                continue;
            }
            active_by_short_id.insert(
                m.spki_hash.device_id().short_display().to_ascii_lowercase(),
                (m.spki_hash, m.device_name.clone()),
            );
        }

        for peer in &mut peers {
            let matched = extract_short_device_id(&peer.instance_id)
                .and_then(|sid| active_by_short_id.get(&sid).cloned())
                .or_else(|| {
                    peer.addresses.iter().find_map(|addr| {
                        let spki = addr_map.get(addr).copied()?;
                        if spki != self_spki && roster.is_trusted_member(&spki) {
                            let name = roster
                                .members
                                .get(&spki)
                                .map(|m| m.device_name.clone())
                                .unwrap_or_default();
                            Some((spki, name))
                        } else {
                            None
                        }
                    })
                });

            if let Some((spki, roster_name)) = matched {
                peer.is_fleet_hint = true;
                peer.known_spki_hash = Some(spki);
                if peer.device_name.is_none() && !roster_name.is_empty() {
                    peer.device_name = Some(roster_name);
                }
            } else if peer
                .known_spki_hash
                .is_some_and(|h| !roster.is_trusted_member(&h))
            {
                peer.is_fleet_hint = false;
                peer.known_spki_hash = None;
            }
        }
        peers
    }

    fn resolve_fleet_spki_for_addr(&self, target_addr: SocketAddr) -> Option<SpkiHash> {
        let self_spki = self.identity.spki_hash();
        for peer in self.discovered_peers() {
            if peer.addresses.contains(&target_addr) {
                if let Some(spki) = peer.known_spki_hash {
                    if spki != self_spki && self.roster.read().is_trusted_member(&spki) {
                        return Some(spki);
                    }
                }
            }
        }
        let cached = self.peer_addr_spki.read().get(&target_addr).copied()?;
        if cached != self_spki && self.roster.read().is_trusted_member(&cached) {
            Some(cached)
        } else {
            None
        }
    }

    pub fn fleet_members(&self) -> Vec<FleetMember> {
        self.roster
            .read()
            .active_members()
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn pending_guest_offers(&self) -> Vec<PendingGuestOfferInfo> {
        self.pending_guest_offers
            .lock()
            .values()
            .map(|e| e.info.clone())
            .collect()
    }

    /// Return recently received text/clipboard snippets (newest first, memory-only §5.4).
    pub fn recent_texts(&self) -> Vec<ReceivedTextItem> {
        self.recent_texts.lock().iter().cloned().collect()
    }

    /// Remove a received text/clipboard snippet from the in-memory inbox.
    pub fn dismiss_text(&self, transfer_id_hex: &str) -> bool {
        let mut ring = self.recent_texts.lock();
        let before = ring.len();
        ring.retain(|item| item.transfer_id_hex != transfer_id_hex);
        ring.len() < before
    }

    /// Return active and recently completed/failed transfers (newest first) for live progress & error UI.
    pub fn active_transfers(&self) -> Vec<ActiveTransferInfo> {
        let cutoff = now_unix_ms() - FINISHED_TRANSFER_RETENTION_MS;
        let mut guard = self.transfers.lock();
        guard.retain(|t| !is_terminal_transfer_status(&t.status) || t.updated_at_ms >= cutoff);
        guard.iter().cloned().collect()
    }

    /// Dismiss a completed/failed/cancelled transfer card from the active transfer list.
    pub fn dismiss_transfer(&self, transfer_id_hex: &str) -> bool {
        let mut guard = self.transfers.lock();
        let before = guard.len();
        guard.retain(|t| {
            t.transfer_id_hex != transfer_id_hex || !is_terminal_transfer_status(&t.status)
        });
        guard.len() < before
    }

    fn register_transfer(&self, info: ActiveTransferInfo) {
        let mut guard = self.transfers.lock();
        guard.retain(|t| t.transfer_id_hex != info.transfer_id_hex);
        guard.push_front(info);
        while guard.len() > MAX_TRACKED_TRANSFERS {
            if let Some(pos) = guard
                .iter()
                .rposition(|t| is_terminal_transfer_status(&t.status))
            {
                guard.remove(pos);
            } else {
                guard.pop_back();
            }
        }
    }

    fn update_transfer_state<F: FnOnce(&mut ActiveTransferInfo)>(
        transfers: &Arc<Mutex<VecDeque<ActiveTransferInfo>>>,
        tid_hex: &str,
        f: F,
    ) {
        let mut guard = transfers.lock();
        if let Some(item) = guard.iter_mut().find(|t| t.transfer_id_hex == tid_hex) {
            f(item);
            item.updated_at_ms = now_unix_ms();
        }
    }

    /// Accept or decline a pending Guest transfer offer (§1.4, §6.7).
    pub fn respond_guest_offer(
        &self,
        offer_id: &str,
        accept: bool,
        block_peer: bool,
    ) -> Result<(), CoreError> {
        let entry = self
            .pending_guest_offers
            .lock()
            .remove(offer_id)
            .ok_or_else(|| CoreError::Invalid(format!("unknown or expired offer '{offer_id}'")))?;
        if block_peer {
            let mut gk = self.guest_gatekeeper.lock();
            gk.block_peer(entry.peer_spki);
            let _ = self.store.save_guest_blocklist(&gk.blocked_list());
        }
        self.guest_gatekeeper.lock().release_offer(&entry.peer_spki);
        let _ = entry.responder.send(accept);
        Ok(())
    }

    /// Send local files/directories to a target peer address (`fleet_pin` enforces Fleet SPKI pinning).
    pub async fn send_files(
        &self,
        target_addr: SocketAddr,
        fleet_pin: Option<SpkiHash>,
        paths: Vec<PathBuf>,
        follow_symlinks: bool,
    ) -> Result<SendResult, CoreError> {
        let mut transfer_id = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut transfer_id);
        let prepared = prepare_files_for_send(transfer_id, &paths, follow_symlinks, None)?;
        self.send_prepared(target_addr, fleet_pin, prepared).await
    }

    /// Send text payload (no disk write on receiver §5.4).
    pub async fn send_text(
        &self,
        target_addr: SocketAddr,
        fleet_pin: Option<SpkiHash>,
        text: String,
        is_clipboard: bool,
    ) -> Result<SendResult, CoreError> {
        let mut transfer_id = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut transfer_id);
        let prepared = prepare_text_for_send(transfer_id, text, is_clipboard)?;
        self.send_prepared(target_addr, fleet_pin, prepared).await
    }

    async fn send_prepared(
        &self,
        target_addr: SocketAddr,
        fleet_pin: Option<SpkiHash>,
        prepared: nearlane_transport::PreparedTransfer,
    ) -> Result<SendResult, CoreError> {
        let tid_hex = hex::encode(prepared.transfer_id);
        let resolved_pin = fleet_pin
            .filter(|h| self.roster.read().is_trusted_member(h))
            .or_else(|| self.resolve_fleet_spki_for_addr(target_addr));
        let is_fleet = resolved_pin.is_some();
        let total_entries = prepared.items.len() as u64;
        let total_bytes = prepared.total_bytes;

        self.register_transfer(ActiveTransferInfo {
            transfer_id_hex: tid_hex.clone(),
            direction: "send".into(),
            peer_name: target_addr.to_string(),
            item_names: prepared.top_level_names.clone(),
            status: "connecting".into(),
            bytes_transferred: 0,
            total_bytes,
            entries_completed: 0,
            total_entries,
            speed_bytes_per_sec: 0,
            error_message: None,
            updated_at_ms: now_unix_ms(),
        });

        let fail_send = |peer_name: &str, peer_spki_hex: String, status: &str, err_msg: String| {
            Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
                t.peer_name = peer_name.to_string();
                t.status = status.to_string();
                t.speed_bytes_per_sec = 0;
                t.error_message = Some(err_msg.clone());
            });
            self.logger.log_event(
                "error",
                "TRANSFER_SEND_FAILED",
                &format!("transfer={} status={} err={}", &tid_hex[..8.min(tid_hex.len())], status, err_msg),
            );
            let _ = self.store.append_history(&TransferHistoryRecord {
                transfer_id_hex: tid_hex.clone(),
                direction: "send".into(),
                peer_name: peer_name.to_string(),
                peer_spki_hex,
                trust_mode: if is_fleet { "fleet".into() } else { "guest".into() },
                status: status.to_string(),
                total_bytes,
                committed_entries: 0,
                rejected_entries: 0,
                skipped_entries: prepared.skipped_symlinks_or_special,
                timestamp_ms: now_unix_ms(),
                dest_path: None,
            });
            let _ = self.events_tx.send(CoreEvent::TransferFailed {
                transfer_id_hex: tid_hex.clone(),
                direction: "send".into(),
                peer_name: peer_name.to_string(),
                error: err_msg,
            });
        };

        let signer: Arc<dyn IdentitySigner> = if is_fleet {
            self.identity.clone()
        } else {
            self.guest_identity.current()
        };
        let policy = match resolved_pin {
            Some(pin) => TrustPolicy::PinExact(pin),
            None => TrustPolicy::AcceptAnyP256,
        };
        let tuning = EndpointTuning::default();
        let local_name = self.settings.read().device_name.clone();
        let client = match create_client_endpoint(
            None,
            signer,
            &local_name,
            policy,
            vec![ALPN_TRANSFER.to_vec()],
            &tuning,
        ) {
            Ok(c) => c,
            Err(e) => {
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&e));
                return Err(e.into());
            }
        };

        let connecting = match client
            .connect(target_addr, "nearlane.local")
            .map_err(TransportError::Connect)
        {
            Ok(c) => c,
            Err(e) => {
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&e));
                return Err(e.into());
            }
        };

        let conn = match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                let te = TransportError::Connection(e);
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&te));
                return Err(te.into());
            }
            Err(_) => {
                let te = TransportError::Timeout(format!(
                    "could not connect to {} within {}s",
                    target_addr,
                    CONNECT_TIMEOUT.as_secs()
                ));
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&te));
                return Err(te.into());
            }
        };

        let link = match tokio::time::timeout(
            CONNECT_TIMEOUT,
            MultiPathLink::initiate_primary(
                conn,
                local_name,
                caps::DEFAULT_V1,
                target_addr.to_string(),
            ),
        )
        .await
        {
            Ok(Ok(l)) => l,
            Ok(Err(e)) => {
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&e));
                return Err(e.into());
            }
            Err(_) => {
                let te = TransportError::Timeout(format!(
                    "handshake with {} timed out after {}s",
                    target_addr,
                    CONNECT_TIMEOUT.as_secs()
                ));
                fail_send(&target_addr.to_string(), String::new(), "failed", describe_transport_error(&te));
                return Err(te.into());
            }
        };

        if is_fleet {
            self.peer_addr_spki
                .write()
                .insert(target_addr, link.peer_spki_hash);
        }

        Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
            t.peer_name = link.peer_device_name.clone();
            t.status = if is_fleet {
                "transferring".into()
            } else {
                "waiting_approval".into()
            };
        });

        // Propagate Fleet roster if connected to a Fleet member
        if is_fleet && (link.negotiated_caps & caps::ROSTER_SYNC) != 0 {
            let ru = self.roster.read().to_wire_update();
            let _ = link
                .primary_path()?
                .send_control(&WireFrame::RosterUpdate(ru))
                .await;
        }

        let (ptx, mut prx) = mpsc::unbounded_channel::<TransferProgressEvent>();
        let ev_tx = self.events_tx.clone();
        let transfers_ref = Arc::clone(&self.transfers);
        let prog_task = tokio::spawn(async move {
            let mut last_emit = Instant::now() - Duration::from_millis(200);
            let mut last_phase = None;
            while let Some(ev) = prx.recv().await {
                let ev_tid_hex = hex::encode(ev.transfer_id);
                Self::update_transfer_state(&transfers_ref, &ev_tid_hex, |t| {
                    t.status = ev.phase.as_str().to_string();
                    t.bytes_transferred = ev.bytes_transferred;
                    t.total_bytes = ev.total_bytes;
                    t.entries_completed = ev.entries_completed;
                    t.total_entries = ev.total_entries;
                    t.speed_bytes_per_sec = ev.speed_bytes_per_sec;
                });
                let phase_changed = last_phase != Some(ev.phase);
                // 10 Hz aggregation (§4.4)
                if phase_changed
                    || last_emit.elapsed() >= Duration::from_millis(100)
                    || ev.bytes_transferred >= ev.total_bytes
                {
                    let _ = ev_tx.send(CoreEvent::TransferProgress {
                        transfer_id_hex: ev_tid_hex,
                        bytes_transferred: ev.bytes_transferred,
                        total_bytes: ev.total_bytes,
                        entries_completed: ev.entries_completed,
                        total_entries: ev.total_entries,
                        speed_bytes_per_sec: ev.speed_bytes_per_sec,
                    });
                    last_emit = Instant::now();
                    last_phase = Some(ev.phase);
                }
            }
        });

        let result = send_transfer_session(&link, &prepared, Some(ptx)).await;
        let _ = prog_task.await;

        let send_res = match result {
            Ok(res) => res,
            Err(e) => {
                let status = if matches!(e, TransportError::Cancelled { .. }) {
                    "cancelled"
                } else {
                    "failed"
                };
                fail_send(
                    &link.peer_device_name,
                    link.peer_spki_hash.to_hex(),
                    status,
                    describe_transport_error(&e),
                );
                link.close_all(b"send-error");
                return Err(e.into());
            }
        };

        let avg_speed = if send_res.elapsed_secs > 0.001 {
            (send_res.bytes_sent as f64 / send_res.elapsed_secs) as u64
        } else {
            0
        };
        Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
            t.status = "completed".into();
            t.bytes_transferred = total_bytes;
            t.entries_completed = total_entries;
            t.speed_bytes_per_sec = avg_speed;
            t.error_message = None;
        });
        self.logger.log_event(
            "info",
            "TRANSFER_SEND_COMPLETED",
            &format!(
                "transfer={} bytes={} entries={}",
                &tid_hex[..8.min(tid_hex.len())],
                send_res.bytes_sent,
                send_res.ack.committed_entries
            ),
        );

        let _ = self.store.append_history(&TransferHistoryRecord {
            transfer_id_hex: tid_hex.clone(),
            direction: "send".into(),
            peer_name: link.peer_device_name.clone(),
            peer_spki_hex: link.peer_spki_hash.to_hex(),
            trust_mode: if is_fleet { "fleet".into() } else { "guest".into() },
            status: "completed".into(),
            total_bytes,
            committed_entries: send_res.ack.committed_entries,
            rejected_entries: send_res.ack.rejected_total,
            skipped_entries: send_res.skipped_local,
            timestamp_ms: now_unix_ms(),
            dest_path: None,
        });
        let _ = self.events_tx.send(CoreEvent::TransferCompleted {
            transfer_id_hex: tid_hex,
            committed_entries: send_res.ack.committed_entries,
            rejected_total: send_res.ack.rejected_total,
            skipped_local: send_res.skipped_local,
        });

        link.close_all(b"done");
        Ok(send_res)
    }

    /// Enqueue files into the sender-side offline queue when a Fleet target is offline (§7.1).
    pub fn enqueue_offline_transfer(
        &self,
        target_spki_hash: SpkiHash,
        target_device_name: String,
        paths: Vec<PathBuf>,
    ) -> Result<OfflineQueueItem, CoreError> {
        let mut transfer_id = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut transfer_id);
        let mut files = Vec::with_capacity(paths.len());
        for p in paths {
            files.push(SourceFileRef::snapshot(p)?);
        }
        let item = OfflineQueueItem {
            id: hex::encode(transfer_id),
            transfer_id,
            target_spki_hash,
            target_device_name,
            files,
            created_at_ms: now_ms(),
            status: QueueItemStatus::Pending,
        };
        self.store.save_queue_item(&item)?;
        Ok(item)
    }

    /// Attempt to deliver all pending offline queue items targeting `peer_spki` now that it is reachable (§7.1).
    pub async fn flush_offline_queue_for_peer(
        &self,
        peer_spki: SpkiHash,
        target_addr: SocketAddr,
    ) -> Result<usize, CoreError> {
        let items = self.store.list_queue_items()?;
        let now = now_ms();
        let mut delivered = 0;

        for mut item in items {
            if item.target_spki_hash != peer_spki {
                continue;
            }
            if item.is_expired(now) {
                let _ = self.store.remove_queue_item(&item.id);
                continue;
            }
            if let Err(changed_path) = item.verify_sources() {
                let path_str = changed_path.to_string_lossy().into_owned();
                item.status = QueueItemStatus::FailedSourceChanged {
                    path: path_str.clone(),
                };
                let _ = self.store.save_queue_item(&item);
                let _ = self.events_tx.send(CoreEvent::OfflineQueueSourceChanged {
                    queue_id: item.id.clone(),
                    path: path_str,
                });
                continue;
            }
            let paths: Vec<PathBuf> = item.files.iter().map(|f| f.path.clone()).collect();
            if self
                .send_files(target_addr, Some(peer_spki), paths, false)
                .await
                .is_ok()
            {
                let _ = self.store.remove_queue_item(&item.id);
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    pub fn link_doctor_report(&self) -> LinkDoctorReport {
        let settings = self.settings.read();
        let active_paths: Vec<ActivePathSummary> = self
            .active_links
            .read()
            .values()
            .flat_map(|link| {
                link.live_paths().into_iter().map(|p| {
                    let m = p.metrics.read();
                    ActivePathSummary {
                        interface: m.label.clone(),
                        kind: "QUIC/mTLS1.3".into(),
                        rate_bytes_per_sec: m.ema_bytes_per_sec as u64,
                    }
                })
            })
            .collect();
        run_link_doctor(
            self.listen_addr.port(),
            settings.allow_vpn,
            settings.allow_vm,
            self.discovered_peers().len(),
            active_paths,
        )
    }

    pub fn export_diagnostics(&self, out_path: &std::path::Path) -> Result<PathBuf, CoreError> {
        let doctor = self.link_doctor_report();
        let p = export_diagnostics_bundle(
            out_path,
            env!("CARGO_PKG_VERSION"),
            &self.device_id().short_display(),
            &format!("{:?}", self.key_storage_kind()),
            &doctor,
            &self.logger,
        )?;
        Ok(p)
    }

    /// Background QUIC connection accept loop dispatching ALPN `nearlane-pair/1` and `nearlane/1`.
    async fn run_accept_loop(self: Arc<Self>) {
        while let Some(incoming) = self.endpoint.accept().await {
            let eng = Arc::clone(&self);
            tokio::spawn(async move {
                match incoming.await {
                    Ok(conn) => {
                        let alpn = conn
                            .handshake_data()
                            .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
                            .and_then(|h| h.protocol);
                        match alpn.as_deref() {
                            Some(ALPN_PAIR) => {
                                if let Err(e) = eng.handle_incoming_pairing(conn).await {
                                    warn!("pairing session failed: {e}");
                                }
                            }
                            _ => {
                                if let Err(e) = eng.handle_incoming_transfer_conn(conn).await {
                                    debug!("transfer connection closed: {e}");
                                }
                            }
                        }
                    }
                    Err(e) => debug!("QUIC accept error: {e}"),
                }
            });
        }
    }

    async fn handle_incoming_pairing(&self, conn: quinn::Connection) -> Result<(), CoreError> {
        let (peer_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
        let (mut send, mut recv) = conn
            .accept_bi()
            .await
            .map_err(nearlane_transport::TransportError::Connection)?;

        let hello_raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let WireFrame::PairHello(peer_hello) = WireFrame::decode(hello_raw)? else {
            return Err(CoreError::Invalid("expected PairHello".into()));
        };

        let reply = PairHello {
            proto_major: nearlane_proto::PROTO_MAJOR,
            proto_minor: nearlane_proto::PROTO_MINOR,
            mode: peer_hello.mode,
            device_name: self.settings.read().device_name.clone(),
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_HELLO,
            &reply,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let proof_raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let WireFrame::PairProof(proof) = WireFrame::decode(proof_raw)? else {
            return Err(CoreError::Invalid("expected PairProof".into()));
        };

        let verified = match peer_hello.mode {
            pair_mode::QR_PINNED => {
                let mut guard = self.pairing_window.lock();
                match guard.as_mut() {
                    Some(win) => win.verify_token(&proof.one_time_token).is_ok(),
                    None => false,
                }
            }
            pair_mode::SAS_NUMERIC => {
                if self.roster.read().is_trusted_member(&peer_spki_hash) {
                    true
                } else if self.guest_gatekeeper.lock().try_admit_offer(peer_spki_hash).is_err() {
                    false
                } else {
                    let sas_code = export_sas_code(&conn).unwrap_or_else(|_| "000000".into());
                    let mut rand_id = [0u8; 8];
                    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut rand_id);
                    let offer_id = format!("pair-{}", hex::encode(rand_id));
                    let info = PendingGuestOfferInfo {
                        offer_id: offer_id.clone(),
                        peer_name: peer_hello.device_name.clone(),
                        peer_spki_hex: peer_spki_hash.to_hex(),
                        sas_code: sas_code.clone(),
                        total_entries: 0,
                        total_bytes: 0,
                        top_level_names: vec!["请求配对为自有设备（确认后互传免弹窗）".into()],
                        has_executable: false,
                        created_at_ms: now_unix_ms(),
                        is_pairing_request: true,
                    };
                    let (tx, rx) = oneshot::channel();
                    self.pending_guest_offers.lock().insert(
                        offer_id.clone(),
                        PendingGuestEntry {
                            info: info.clone(),
                            peer_spki: peer_spki_hash,
                            responder: tx,
                        },
                    );
                    let _ = self.events_tx.send(CoreEvent::GuestOfferPending {
                        offer_id: info.offer_id,
                        peer_name: info.peer_name,
                        peer_spki_hex: info.peer_spki_hex,
                        sas_code: info.sas_code,
                        total_entries: 0,
                        total_bytes: 0,
                        top_level_names: info.top_level_names,
                        has_executable: false,
                        is_pairing_request: true,
                    });
                    match tokio::time::timeout(SAS_PAIR_TIMEOUT, rx).await {
                        Ok(Ok(yes)) => yes,
                        _ => {
                            self.pending_guest_offers.lock().remove(&offer_id);
                            self.guest_gatekeeper.lock().release_offer(&peer_spki_hash);
                            false
                        }
                    }
                }
            }
            _ => false,
        };

        if !verified {
            let reject = PairConfirm {
                accepted: false,
                roster_update: None,
                presence_key: None,
            };
            let _ = write_envelope_async(
                &mut send,
                nearlane_proto::frame_type::PAIR_CONFIRM,
                &reject,
                MAX_CONTROL_FRAME_BYTES,
            )
            .await;
            return Err(CoreError::Invalid("pairing rejected, expired, or window closed".into()));
        }

        // Introduce peer into our Fleet roster & send signed RosterUpdate + PresenceKeyUpdate (§5.1)
        let (ru, pk, member) = {
            let mut roster = self.roster.write();
            let member = if let Some(existing) = roster
                .members
                .get(&peer_spki_hash)
                .filter(|_| roster.is_trusted_member(&peer_spki_hash))
                .cloned()
            {
                existing
            } else {
                roster.introduce_member(
                    self.identity.as_ref(),
                    peer_spki_der,
                    peer_hello.device_name.clone(),
                )?
            };
            self.store.save_roster(&roster)?;
            (
                roster.to_wire_update(),
                roster.current_presence_key_wire(),
                member,
            )
        };

        let confirm = PairConfirm {
            accepted: true,
            roster_update: Some(ru),
            presence_key: Some(pk),
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PAIR_CONFIRM,
            &confirm,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;
        let _ = send.finish();

        let _ = self.events_tx.send(CoreEvent::FleetMemberAdded {
            device_name: member.device_name,
            spki_hex: member.spki_hash.to_hex(),
            introducer_spki_hex: member.introducer_spki_hash.to_hex(),
        });
        info!(peer = %peer_spki_hash.device_id().short_display(), "accepted QR pairing");
        // Keep the QUIC connection alive briefly until the peer finishes reading PairConfirm and closes cleanly.
        let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
        Ok(())
    }

    async fn handle_incoming_transfer_conn(
        self: &Arc<Self>,
        conn: quinn::Connection,
    ) -> Result<(), CoreError> {
        let remote_label = conn.remote_address().to_string();
        match classify_incoming_connection(conn).await? {
            IncomingConnectionKind::Secondary {
                conn,
                send,
                recv,
                attach,
            } => {
                let link_opt = self.active_links.read().get(&attach.link_id).cloned();
                let Some(link) = link_opt else {
                    return Err(CoreError::Invalid("PathAttach for unknown link_id".into()));
                };
                link.verify_and_accept_secondary(conn, send, recv, &attach, remote_label)?;
                return Ok(());
            }
            IncomingConnectionKind::Primary {
                conn,
                mut send,
                recv,
                hello,
                peer_spki_hash,
                tls_exporter,
            } => {
                let reply = nearlane_proto::Hello {
                    proto_major: nearlane_proto::PROTO_MAJOR,
                    proto_minor: nearlane_proto::PROTO_MINOR,
                    caps: caps::DEFAULT_V1,
                    link_id: hello.link_id,
                    device_name: self.settings.read().device_name.clone(),
                };
                write_envelope_async(
                    &mut send,
                    nearlane_proto::frame_type::HELLO,
                    &reply,
                    MAX_CONTROL_FRAME_BYTES,
                )
                .await?;

                let sas_code = export_sas_code(&conn).unwrap_or_else(|_| "000000".into());
                let is_fleet = self.roster.read().is_trusted_member(&peer_spki_hash);

                // Assemble MultiPathLink around accepted primary connection
                let primary_handle = Arc::new(nearlane_transport::PathHandle {
                    path_id: 0,
                    connection: conn,
                    control_send: tokio::sync::Mutex::new(send),
                    control_recv: tokio::sync::Mutex::new(recv),
                    tls_exporter,
                    metrics: RwLock::new(nearlane_transport::PathMetrics::new(0, remote_label)),
                });

                // Use a minimal link session loop on primary control stream
                let link = build_accepted_link(
                    hello.link_id,
                    peer_spki_hash,
                    hello.device_name.clone(),
                    caps::DEFAULT_V1 & hello.caps,
                    primary_handle,
                );
                self.active_links.write().insert(hello.link_id, Arc::clone(&link));

                loop {
                    let frame = match link.primary_path()?.recv_control().await {
                        Ok(Some(f)) => f,
                        _ => break,
                    };
                    match frame {
                        WireFrame::RosterUpdate(ru) if is_fleet => {
                            let diff = {
                                let mut r = self.roster.write();
                                let d = r.apply_roster_update(&ru, None)?;
                                self.store.save_roster(&r)?;
                                d
                            };
                            for m in diff.added_members {
                                let _ = self.events_tx.send(CoreEvent::FleetMemberAdded {
                                    device_name: m.device_name,
                                    spki_hex: m.spki_hash.to_hex(),
                                    introducer_spki_hex: m.introducer_spki_hash.to_hex(),
                                });
                            }
                            for rev in diff.revoked_hashes {
                                let _ = self.events_tx.send(CoreEvent::FleetMemberRevoked {
                                    spki_hex: rev.to_hex(),
                                });
                            }
                        }
                        WireFrame::PresenceKeyUpdate(pku) if is_fleet => {
                            let mut r = self.roster.write();
                            if r.apply_presence_key_update(&pku, None)? {
                                self.store.save_roster(&r)?;
                            }
                        }
                        WireFrame::SessionOffer(offer) => {
                            let decision = self
                                .evaluate_offer(&offer, is_fleet, peer_spki_hash, &hello.device_name, &sas_code)
                                .await;
                            let was_accepted = matches!(&decision, OfferDecision::Accept { .. });
                            let dest_for_history = match &decision {
                                OfferDecision::Accept { dest_root, .. } => {
                                    Some(dest_root.to_string_lossy().into_owned())
                                }
                                OfferDecision::Reject { .. } => None,
                            };
                            let tid_hex = hex::encode(offer.transfer_id);
                            let total_bytes = offer.total_bytes;
                            let total_entries = offer.total_entries;

                            if was_accepted {
                                self.register_transfer(ActiveTransferInfo {
                                    transfer_id_hex: tid_hex.clone(),
                                    direction: "receive".into(),
                                    peer_name: hello.device_name.clone(),
                                    item_names: offer.top_level_names.clone(),
                                    status: "transferring".into(),
                                    bytes_transferred: 0,
                                    total_bytes,
                                    entries_completed: 0,
                                    total_entries,
                                    speed_bytes_per_sec: 0,
                                    error_message: None,
                                    updated_at_ms: now_unix_ms(),
                                });
                            }

                            let (ptx, mut prx) = mpsc::unbounded_channel::<TransferProgressEvent>();
                            let ev_tx = self.events_tx.clone();
                            let transfers_ref = Arc::clone(&self.transfers);
                            let prog_task = tokio::spawn(async move {
                                let mut last_emit = Instant::now() - Duration::from_millis(200);
                                let mut last_phase = None;
                                while let Some(ev) = prx.recv().await {
                                    let ev_tid_hex = hex::encode(ev.transfer_id);
                                    Self::update_transfer_state(&transfers_ref, &ev_tid_hex, |t| {
                                        t.status = ev.phase.as_str().to_string();
                                        t.bytes_transferred = ev.bytes_transferred;
                                        t.total_bytes = ev.total_bytes;
                                        t.entries_completed = ev.entries_completed;
                                        t.total_entries = ev.total_entries;
                                        t.speed_bytes_per_sec = ev.speed_bytes_per_sec;
                                    });
                                    let phase_changed = last_phase != Some(ev.phase);
                                    if phase_changed
                                        || last_emit.elapsed() >= Duration::from_millis(100)
                                        || ev.bytes_transferred >= ev.total_bytes
                                    {
                                        let _ = ev_tx.send(CoreEvent::TransferProgress {
                                            transfer_id_hex: ev_tid_hex,
                                            bytes_transferred: ev.bytes_transferred,
                                            total_bytes: ev.total_bytes,
                                            entries_completed: ev.entries_completed,
                                            total_entries: ev.total_entries,
                                            speed_bytes_per_sec: ev.speed_bytes_per_sec,
                                        });
                                        last_emit = Instant::now();
                                        last_phase = Some(ev.phase);
                                    }
                                }
                            });

                            let outcome =
                                receive_transfer_session(&link, offer, decision, Some(ptx)).await;
                            let _ = prog_task.await;

                            match outcome {
                                Ok(ReceiveOutcome::FilesCommitted(ack)) => {
                                    Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
                                        t.status = "completed".into();
                                        t.bytes_transferred = total_bytes;
                                        t.entries_completed = total_entries;
                                        t.error_message = None;
                                    });
                                    self.logger.log_event(
                                        "info",
                                        "TRANSFER_RECEIVE_COMPLETED",
                                        &format!(
                                            "transfer={} bytes={} entries={}",
                                            &tid_hex[..8.min(tid_hex.len())],
                                            total_bytes,
                                            ack.committed_entries
                                        ),
                                    );
                                    let _ = self.store.append_history(&TransferHistoryRecord {
                                        transfer_id_hex: tid_hex.clone(),
                                        direction: "receive".into(),
                                        peer_name: hello.device_name.clone(),
                                        peer_spki_hex: peer_spki_hash.to_hex(),
                                        trust_mode: if is_fleet { "fleet".into() } else { "guest".into() },
                                        status: "completed".into(),
                                        total_bytes,
                                        committed_entries: ack.committed_entries,
                                        rejected_entries: ack.rejected_total,
                                        skipped_entries: 0,
                                        timestamp_ms: now_unix_ms(),
                                        dest_path: dest_for_history,
                                    });
                                    let _ = self.events_tx.send(CoreEvent::TransferCompleted {
                                        transfer_id_hex: tid_hex,
                                        committed_entries: ack.committed_entries,
                                        rejected_total: ack.rejected_total,
                                        skipped_local: 0,
                                    });
                                }
                                Ok(ReceiveOutcome::TextReceived {
                                    transfer_id,
                                    kind,
                                    text,
                                }) => {
                                    let tid_hex = hex::encode(transfer_id);
                                    let ts_ms = now_unix_ms();
                                    let byte_len = text.len() as u64;
                                    Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
                                        t.status = "completed".into();
                                        t.bytes_transferred = byte_len;
                                        t.entries_completed = 1;
                                        t.error_message = None;
                                    });
                                    self.logger.log_event(
                                        "info",
                                        "TRANSFER_RECEIVE_COMPLETED",
                                        &format!("transfer={} kind=text bytes={}", &tid_hex[..8.min(tid_hex.len())], byte_len),
                                    );
                                    let kind_label = if kind == nearlane_proto::transfer_kind::CLIPBOARD {
                                        "clipboard".to_string()
                                    } else {
                                        "text".to_string()
                                    };
                                    {
                                        let mut ring = self.recent_texts.lock();
                                        ring.push_front(ReceivedTextItem {
                                            transfer_id_hex: tid_hex.clone(),
                                            peer_name: hello.device_name.clone(),
                                            kind: kind_label,
                                            text: text.clone(),
                                            timestamp_ms: ts_ms,
                                        });
                                        while ring.len() > 32 {
                                            ring.pop_back();
                                        }
                                    }
                                    let _ = self.store.append_history(&TransferHistoryRecord {
                                        transfer_id_hex: tid_hex.clone(),
                                        direction: "receive".into(),
                                        peer_name: hello.device_name.clone(),
                                        peer_spki_hex: peer_spki_hash.to_hex(),
                                        trust_mode: if is_fleet { "fleet".into() } else { "guest".into() },
                                        status: "completed".into(),
                                        total_bytes: byte_len,
                                        committed_entries: 1,
                                        rejected_entries: 0,
                                        skipped_entries: 0,
                                        timestamp_ms: ts_ms,
                                        dest_path: None,
                                    });
                                    let _ = self.events_tx.send(CoreEvent::TextReceived {
                                        transfer_id_hex: tid_hex,
                                        peer_name: hello.device_name.clone(),
                                        kind,
                                        text,
                                    });
                                }
                                Err(e) => {
                                    warn!(transfer = %tid_hex, error = %e, "receive session failed");
                                    let is_clean_reject = matches!(e, TransportError::VerdictRejected { .. });
                                    if was_accepted {
                                        let status = if matches!(e, TransportError::Cancelled { .. }) {
                                            "cancelled"
                                        } else {
                                            "failed"
                                        };
                                        let err_msg = describe_transport_error(&e);
                                        Self::update_transfer_state(&self.transfers, &tid_hex, |t| {
                                            t.status = status.to_string();
                                            t.speed_bytes_per_sec = 0;
                                            t.error_message = Some(err_msg.clone());
                                        });
                                        self.logger.log_event(
                                            "error",
                                            "TRANSFER_RECEIVE_FAILED",
                                            &format!(
                                                "transfer={} status={} err={}",
                                                &tid_hex[..8.min(tid_hex.len())],
                                                status,
                                                err_msg
                                            ),
                                        );
                                        let _ = self.store.append_history(&TransferHistoryRecord {
                                            transfer_id_hex: tid_hex.clone(),
                                            direction: "receive".into(),
                                            peer_name: hello.device_name.clone(),
                                            peer_spki_hex: peer_spki_hash.to_hex(),
                                            trust_mode: if is_fleet { "fleet".into() } else { "guest".into() },
                                            status: status.to_string(),
                                            total_bytes,
                                            committed_entries: 0,
                                            rejected_entries: 0,
                                            skipped_entries: 0,
                                            timestamp_ms: now_unix_ms(),
                                            dest_path: dest_for_history,
                                        });
                                        let _ = self.events_tx.send(CoreEvent::TransferFailed {
                                            transfer_id_hex: tid_hex.clone(),
                                            direction: "receive".into(),
                                            peer_name: hello.device_name.clone(),
                                            error: err_msg,
                                        });
                                    }
                                    if !is_clean_reject {
                                        // Allow any WireFrame::Error frame to flush to the peer before closing the QUIC connection.
                                        if let Ok(primary) = link.primary_path() {
                                            let _ = tokio::time::timeout(
                                                Duration::from_millis(300),
                                                primary.connection.closed(),
                                            )
                                            .await;
                                        }
                                        link.close_all(b"receive-error");
                                        break;
                                    }
                                }
                            }
                        }
                        WireFrame::Heartbeat(_) => {}
                        _ => {}
                    }
                }

                self.active_links.write().remove(&hello.link_id);
                Ok(())
            }
        }
    }

    async fn evaluate_offer(
        &self,
        offer: &SessionOffer,
        is_fleet: bool,
        peer_spki: SpkiHash,
        peer_name: &str,
        sas_code: &str,
    ) -> OfferDecision {
        // Guest requires rate-limit admission + manual user approval within 60s (§1.4, §6.7)
        if !is_fleet {
            if let Err(vcode) = self.guest_gatekeeper.lock().try_admit_offer(peer_spki) {
                return OfferDecision::Reject {
                    verdict_code: vcode,
                    missing_bytes: 0,
                };
            }
            let offer_id = hex::encode(offer.transfer_id);
            let has_executable = offer
                .top_level_names
                .iter()
                .any(|n| nearlane_storage::is_executable_filename(n));
            let info = PendingGuestOfferInfo {
                offer_id: offer_id.clone(),
                peer_name: peer_name.to_string(),
                peer_spki_hex: peer_spki.to_hex(),
                sas_code: sas_code.to_string(),
                total_entries: offer.total_entries,
                total_bytes: offer.total_bytes,
                top_level_names: offer.top_level_names.clone(),
                has_executable,
                created_at_ms: now_unix_ms(),
                is_pairing_request: false,
            };
            let (tx, rx) = oneshot::channel();
            self.pending_guest_offers.lock().insert(
                offer_id.clone(),
                PendingGuestEntry {
                    info: info.clone(),
                    peer_spki,
                    responder: tx,
                },
            );
            let _ = self.events_tx.send(CoreEvent::GuestOfferPending {
                offer_id: info.offer_id,
                peer_name: info.peer_name,
                peer_spki_hex: info.peer_spki_hex,
                sas_code: info.sas_code,
                total_entries: info.total_entries,
                total_bytes: info.total_bytes,
                top_level_names: info.top_level_names,
                has_executable: info.has_executable,
                is_pairing_request: false,
            });

            let accepted = match tokio::time::timeout(GUEST_OFFER_TIMEOUT, rx).await {
                Ok(Ok(yes)) => yes,
                _ => {
                    // 60-second auto-decline (§6.7)
                    self.pending_guest_offers.lock().remove(&offer_id);
                    self.guest_gatekeeper.lock().release_offer(&peer_spki);
                    false
                }
            };
            if !accepted {
                return OfferDecision::Reject {
                    verdict_code: verdict_code::DECLINED,
                    missing_bytes: 0,
                };
            }
        }

        let pol = self.policy.read();
        let (dest_root, conflict_policy, target_mode) =
            pol.resolve_destination(is_fleet, &offer.top_level_names);
        let security_policy = pol.security_policy_for_peer(is_fleet, &peer_spki);
        OfferDecision::Accept {
            dest_root,
            private_staging_base: Some(self.data_dir.join("private-staging")),
            target_mode,
            conflict_policy,
            security_policy,
            space_reserve_bytes: self.space_reserve_bytes,
        }
    }
}

/// Helper constructing an accepted `MultiPathLink` directly from a pre-handshaked `PathHandle`.
fn build_accepted_link(
    link_id: [u8; 16],
    peer_spki_hash: SpkiHash,
    peer_device_name: String,
    negotiated_caps: u64,
    primary: Arc<nearlane_transport::PathHandle>,
) -> Arc<MultiPathLink> {
    // Expose constructor on MultiPathLink cleanly
    MultiPathLink::from_accepted_primary(
        link_id,
        peer_spki_hash,
        peer_device_name,
        negotiated_caps,
        primary,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sas_pairing_enables_zero_prompt_auto_accept_transfers() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let recv_b = dir_b.path().join("recv");
        std::fs::create_dir_all(&recv_b).unwrap();

        let alice = NearlaneEngine::start(EngineConfig {
            data_dir: dir_a.path().to_path_buf(),
            bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            listen_port: Some(0),
            device_name: Some("Alice Mac".into()),
            enable_mdns: false,
            enable_keepalive: false,
            space_reserve_bytes: 1024 * 1024,
        })
        .await
        .unwrap();

        let bob = NearlaneEngine::start(EngineConfig {
            data_dir: dir_b.path().to_path_buf(),
            bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            listen_port: Some(0),
            device_name: Some("Bob Android".into()),
            enable_mdns: false,
            enable_keepalive: false,
            space_reserve_bytes: 1024 * 1024,
        })
        .await
        .unwrap();
        bob.set_default_receive_dir(recv_b.clone()).unwrap();

        let bob_addr = bob.listen_addr;
        let bob_clone = Arc::clone(&bob);
        let approver = tokio::spawn(async move {
            for _ in 0..80 {
                let offers = bob_clone.pending_guest_offers();
                if let Some(o) = offers.into_iter().find(|x| x.is_pairing_request) {
                    assert_eq!(o.peer_name, "Alice Mac");
                    assert_eq!(o.sas_code.len(), 6);
                    bob_clone.respond_guest_offer(&o.offer_id, true, false).unwrap();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("Bob never received SAS pairing request");
        });

        let paired = alice.request_sas_pairing(bob_addr).await.unwrap();
        approver.await.unwrap();
        assert_eq!(paired.device_name, "Bob Android");
        assert!(alice.roster.read().is_trusted_member(&bob.spki_hash()));
        assert!(bob.roster.read().is_trusted_member(&alice.spki_hash()));

        // Send a file WITHOUT explicitly passing fleet_pin: engine must auto-resolve Fleet SPKI
        // and Bob must auto-accept with ZERO Guest approval popups!
        let sample = dir_a.path().join("auto-fleet.txt");
        std::fs::write(&sample, b"hello paired fleet!").unwrap();
        let res = alice
            .send_files(bob_addr, None, vec![sample], false)
            .await
            .unwrap();
        assert_eq!(res.ack.committed_entries, 1);
        assert!(bob.pending_guest_offers().is_empty());
        assert_eq!(
            std::fs::read(recv_b.join("auto-fleet.txt")).unwrap(),
            b"hello paired fleet!"
        );

        // Verify short device ID helper matches mDNS instance labels cleanly
        let short = bob.device_id().short_display();
        assert_eq!(
            extract_short_device_id(&format!("nl-{short}._nearlane._udp.local")),
            Some(short.to_ascii_lowercase())
        );

        // Revoking removes peer from trusted Fleet
        bob.revoke_fleet_member(alice.spki_hash()).unwrap();
        assert!(!bob.roster.read().is_trusted_member(&alice.spki_hash()));
    }
}
