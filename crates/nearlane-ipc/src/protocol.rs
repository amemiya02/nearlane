//! Local IPC Wire Frames reusing `nearlane-proto` envelope + version negotiation (§4.4).

use nearlane_core::{
    ActiveTransferInfo, CoreEvent, LinkDoctorReport, OfflineQueueItem, PendingGuestOfferInfo,
    ReceivedTextItem, TransferHistoryRecord,
};
use nearlane_discovery::{DiscoveredPeer, VisibilityMode};
use nearlane_identity::{FleetMember, KeyStorageKind};
use nearlane_proto::{MAX_CONTROL_FRAME_BYTES, ProtoError, RawEnvelope, decode_forward_compat, encode_envelope};
use serde::{Deserialize, Serialize};

pub const IPC_MAJOR: u16 = 1;
pub const IPC_MINOR: u16 = 0;
/// Daemon supports both current (`v1`) and previous (`v0`) IPC major versions (§4.4).
pub const IPC_MIN_SUPPORTED_MAJOR: u16 = 0;

pub mod ipc_frame_type {
    pub const HELLO: u64 = 0x01;
    pub const REQUEST: u64 = 0x03;
    pub const RESPONSE: u64 = 0x05;
    pub const EVENT: u64 = 0x07;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcHello {
    pub ipc_major: u16,
    pub ipc_minor: u16,
    pub client_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub device_name: String,
    pub device_id: String,
    pub spki_hash: String,
    pub key_storage: KeyStorageKind,
    pub listen_port: u16,
    pub visibility: VisibilityMode,
    pub fleet_count: usize,
    pub discovered_count: usize,
    pub pending_guest_count: usize,
    pub offline_queue_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingStartInfo {
    pub qr_uri: String,
    pub spki_hash: String,
    pub expires_in_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendOutcomeDto {
    pub transfer_id_hex: String,
    pub committed_entries: u64,
    pub rejected_total: u64,
    pub skipped_local: u64,
    pub bytes_sent: u64,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum IpcRequest {
    Status,
    ListPeers,
    SendFiles {
        target_addr: String,
        fleet_spki_hex: Option<String>,
        paths: Vec<String>,
        follow_symlinks: bool,
    },
    SendText {
        target_addr: String,
        fleet_spki_hex: Option<String>,
        text: String,
        is_clipboard: bool,
    },
    EnqueueOffline {
        target_spki_hex: String,
        target_device_name: String,
        paths: Vec<String>,
    },
    PairOpen,
    PairClose,
    PairJoinQr {
        qr_uri: String,
        override_addr: Option<String>,
    },
    PairRequest {
        target_addr: String,
    },
    FleetList,
    FleetRevoke {
        spki_hex: String,
    },
    GuestList,
    GuestRespond {
        offer_id: String,
        accept: bool,
        block_peer: bool,
    },
    QueueList,
    QueueCancel {
        queue_id: String,
    },
    History {
        limit: usize,
    },
    RecentTexts,
    DismissText {
        transfer_id_hex: String,
    },
    Transfers,
    DismissTransfer {
        transfer_id_hex: String,
    },
    SetVisibility {
        mode: VisibilityMode,
    },
    LinkDoctor,
    DiagExport {
        output_path: String,
    },
    /// Subscribe to 10 Hz aggregated live core events (§4.4).
    SubscribeEvents,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum IpcResponse {
    Ok,
    Error { code: u16, message: String },
    Status(DaemonStatus),
    Peers(Vec<DiscoveredPeer>),
    SendOutcome(SendOutcomeDto),
    PairingStarted(PairingStartInfo),
    FleetMember(FleetMember),
    FleetMembers(Vec<FleetMember>),
    GuestOffers(Vec<PendingGuestOfferInfo>),
    QueueItems(Vec<OfflineQueueItem>),
    History(Vec<TransferHistoryRecord>),
    RecentTexts(Vec<ReceivedTextItem>),
    Transfers(Vec<ActiveTransferInfo>),
    Doctor(LinkDoctorReport),
    DiagExported { path: String },
    Subscribed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEventEnvelope {
    pub event: CoreEvent,
}

pub fn encode_ipc_hello(hello: &IpcHello) -> Result<Vec<u8>, ProtoError> {
    encode_envelope(ipc_frame_type::HELLO, hello, MAX_CONTROL_FRAME_BYTES)
}

pub fn encode_ipc_request(req: &IpcRequest) -> Result<Vec<u8>, ProtoError> {
    // Encode as JSON string inside postcard for rich tagged enum forward compatibility across IPC versions
    let json = serde_json::to_string(req).map_err(|e| ProtoError::Encode(e.to_string()))?;
    encode_envelope(ipc_frame_type::REQUEST, &json, MAX_CONTROL_FRAME_BYTES)
}

pub fn encode_ipc_response(resp: &IpcResponse) -> Result<Vec<u8>, ProtoError> {
    let json = serde_json::to_string(resp).map_err(|e| ProtoError::Encode(e.to_string()))?;
    encode_envelope(ipc_frame_type::RESPONSE, &json, MAX_CONTROL_FRAME_BYTES)
}

pub fn encode_ipc_event(ev: &IpcEventEnvelope) -> Result<Vec<u8>, ProtoError> {
    let json = serde_json::to_string(ev).map_err(|e| ProtoError::Encode(e.to_string()))?;
    encode_envelope(ipc_frame_type::EVENT, &json, MAX_CONTROL_FRAME_BYTES)
}

pub fn decode_ipc_hello(raw: &RawEnvelope) -> Result<IpcHello, ProtoError> {
    decode_forward_compat(&raw.payload)
}

pub fn decode_ipc_request(raw: &RawEnvelope) -> Result<IpcRequest, ProtoError> {
    let json: String = decode_forward_compat(&raw.payload)?;
    serde_json::from_str(&json).map_err(|e| ProtoError::Decode(e.to_string()))
}

pub fn decode_ipc_response(raw: &RawEnvelope) -> Result<IpcResponse, ProtoError> {
    let json: String = decode_forward_compat(&raw.payload)?;
    serde_json::from_str(&json).map_err(|e| ProtoError::Decode(e.to_string()))
}

pub fn decode_ipc_event(raw: &RawEnvelope) -> Result<IpcEventEnvelope, ProtoError> {
    let json: String = decode_forward_compat(&raw.payload)?;
    serde_json::from_str(&json).map_err(|e| ProtoError::Decode(e.to_string()))
}
