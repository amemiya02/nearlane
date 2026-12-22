//! The frames that devices exchange. To stay compatible with released versions:
//!
//! - Structs only grow at the end, by fields read with [`or_missing`].
//! - Codes are numbers, because unknown enum variants do not decode.
//! - Whatever a frame can make the receiver allocate has a limit.

use serde::{Deserialize, Deserializer, Serialize};

use crate::codes::preview_kind;
use crate::envelope::{ProtoError, RawEnvelope, decode_forward_compat, encode_envelope};
use crate::{
    ARENA_MAX_PAYLOAD, CHUNK_SIZE, MAX_BULK_FRAME_BYTES, MAX_CONTROL_FRAME_BYTES, MAX_MANIFEST_PAGE_ENTRIES,
    MAX_PREVIEW_JPEG_BYTES, MAX_PREVIEW_TEXT_BYTES, MAX_REJECTED_ENTRIES, MAX_SESSION_BYTES, MAX_SESSION_ENTRIES,
    MAX_TOP_LEVEL_NAMES, frame_type,
};

/// Read a field at the end of a frame that older versions do not send.
fn or_missing<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(from: D) -> Result<T, D::Error> {
    Ok(T::deserialize(from).unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub proto_major: u16,
    pub proto_minor: u16,
    pub caps: u64,
    pub link_id: [u8; 16],
    pub device_name: String,
    /// For the code that people compare. Whoever connects commits to a number here, the other side
    /// answers with its own, and [`SessionOffer::sas_reveal`] opens the commitment. So nobody in
    /// between can try numbers until both sides show the same code. Zero up to version 0.1.4.
    #[serde(deserialize_with = "or_missing")]
    pub sas: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    pub kind: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOffer {
    pub transfer_id: [u8; 16],
    pub manifest_root: [u8; 32],
    pub kind: u16,
    pub total_entries: u64,
    pub total_bytes: u64,
    pub max_file_bytes: u64,
    pub top_level_names: Vec<String>,
    pub preview: Option<Preview>,
    /// The number that [`Hello::sas`] committed to.
    #[serde(deserialize_with = "or_missing")]
    pub sas_reveal: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionVerdict {
    pub transfer_id: [u8; 16],
    pub code: u16,
    pub missing_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub index: u32,
    pub kind: u8,
    pub rel_path: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub exec: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestPage {
    pub transfer_id: [u8; 16],
    pub page_seq: u32,
    pub is_last: bool,
    pub entries: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeFileBitmap {
    pub file_index: u32,
    /// Bit `i` (LSB first in byte `i / 8`) is 1 if chunk `i` is verified and synced.
    pub chunk_bitmap: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeStatePage {
    pub transfer_id: [u8; 16],
    pub page_seq: u32,
    pub is_last: bool,
    /// Bitset indexed by `file_index` for already-completed small files.
    pub small_file_bitmap_offset: u32,
    pub small_file_bitmap: Vec<u8>,
    pub large_files: Vec<LargeFileBitmap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaEntry {
    pub file_index: u32,
    pub offset: u32,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaHeader {
    pub transfer_id: [u8; 16],
    pub arena_seq: u32,
    pub payload_bytes: u32,
    pub batch_hash: [u8; 32],
    pub entries: Vec<ArenaEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaAck {
    pub transfer_id: [u8; 16],
    pub arena_seq: u32,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkHeader {
    pub transfer_id: [u8; 16],
    pub file_index: u32,
    pub chunk_index: u32,
    pub chunk_len: u32,
    pub chunk_hash: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkAck {
    pub transfer_id: [u8; 16],
    pub file_index: u32,
    pub chunk_index: u32,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSeal {
    pub transfer_id: [u8; 16],
    pub file_index: u32,
    pub chunk_count: u32,
    pub hashlist_root: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HashListRequest {
    pub transfer_id: [u8; 16],
    pub file_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCommit {
    pub transfer_id: [u8; 16],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedEntry {
    pub index: u32,
    pub reason: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCommitAck {
    pub transfer_id: [u8; 16],
    pub committed_entries: u64,
    pub rejected_total: u64,
    pub rejected: Vec<RejectedEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cancel {
    pub transfer_id: [u8; 16],
    pub reason: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorFrame {
    pub code: u16,
    pub transfer_id: Option<[u8; 16]>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntryWire {
    pub spki_der: Vec<u8>,
    pub device_name: String,
    pub introducer_spki_hash: [u8; 32],
    pub signature: Vec<u8>,
    pub added_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TombstoneWire {
    pub target_spki_hash: [u8; 32],
    pub revoker_spki_hash: [u8; 32],
    pub signature: Vec<u8>,
    pub revoked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterUpdate {
    pub entries: Vec<RosterEntryWire>,
    pub tombstones: Vec<TombstoneWire>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceKeyUpdate {
    pub version: u64,
    pub key: [u8; 32],
    pub issuer_spki_hash: [u8; 32],
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairHello {
    pub proto_major: u16,
    pub proto_minor: u16,
    pub mode: u16,
    pub device_name: String,
    /// Like [`Hello::sas`], opened by [`PairProof::sas_reveal`].
    #[serde(deserialize_with = "or_missing")]
    pub sas: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairProof {
    /// For QR pairing: the 128-bit one-time token from the QR payload.
    /// For SAS numeric pairing: empty or zeroed (authenticated via TLS exporter SAS).
    pub one_time_token: [u8; 16],
    pub accepted: bool,
    #[serde(deserialize_with = "or_missing")]
    pub sas_reveal: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairConfirm {
    pub accepted: bool,
    pub roster_update: Option<RosterUpdate>,
    pub presence_key: Option<PresenceKeyUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub seq: u64,
    pub timestamp_ms: i64,
}

/// Declares [`WireFrame`]: each frame with its type, size limit and, if needed, a check that both
/// sending and receiving run.
macro_rules! frames {
    ($($name:ident($body:ident) = $id:ident, $limit:ident $(, $check:ident)?;)*) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum WireFrame {
            $($name($body),)*
            /// From a newer version, and safe to ignore.
            UnknownNonCritical { frame_type: u64 },
        }

        impl WireFrame {
            /// For error messages.
            pub fn name(&self) -> &'static str {
                match self {
                    $(Self::$name(_) => stringify!($name),)*
                    Self::UnknownNonCritical { .. } => "unknown",
                }
            }

            pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
                match self {
                    $(Self::$name(body) => {
                        $(body.$check()?;)?
                        encode_envelope(frame_type::$id, body, $limit)
                    })*
                    Self::UnknownNonCritical { .. } => Err(ProtoError::Encode("an unknown frame".into())),
                }
            }

            pub fn decode(raw: RawEnvelope) -> Result<Self, ProtoError> {
                match raw.frame_type {
                    $(frame_type::$id => {
                        let body: $body = decode_forward_compat(&raw.payload)?;
                        $(body.$check()?;)?
                        Ok(Self::$name(body))
                    })*
                    other if frame_type::is_critical(other) => Err(ProtoError::UnknownCriticalFrame(other)),
                    other => Ok(Self::UnknownNonCritical { frame_type: other }),
                }
            }
        }
    };
}

frames! {
    Hello(Hello) = HELLO, MAX_CONTROL_FRAME_BYTES;
    SessionOffer(SessionOffer) = SESSION_OFFER, MAX_CONTROL_FRAME_BYTES, validate;
    SessionVerdict(SessionVerdict) = SESSION_VERDICT, MAX_CONTROL_FRAME_BYTES;
    FileSeal(FileSeal) = FILE_SEAL, MAX_CONTROL_FRAME_BYTES;
    SessionCommit(SessionCommit) = SESSION_COMMIT, MAX_CONTROL_FRAME_BYTES;
    SessionCommitAck(SessionCommitAck) = SESSION_COMMIT_ACK, MAX_CONTROL_FRAME_BYTES, validate;
    Cancel(Cancel) = CANCEL, MAX_CONTROL_FRAME_BYTES;
    Error(ErrorFrame) = ERROR, MAX_CONTROL_FRAME_BYTES;
    ChunkAck(ChunkAck) = CHUNK_ACK, MAX_CONTROL_FRAME_BYTES;
    ArenaAck(ArenaAck) = ARENA_ACK, MAX_CONTROL_FRAME_BYTES;
    RosterUpdate(RosterUpdate) = ROSTER_UPDATE, MAX_CONTROL_FRAME_BYTES;
    PresenceKeyUpdate(PresenceKeyUpdate) = PRESENCE_KEY_UPDATE, MAX_CONTROL_FRAME_BYTES;
    HashListRequest(HashListRequest) = HASHLIST_REQUEST, MAX_CONTROL_FRAME_BYTES;
    ManifestPage(ManifestPage) = MANIFEST_PAGE, MAX_BULK_FRAME_BYTES, validate;
    ResumeStatePage(ResumeStatePage) = RESUME_STATE_PAGE, MAX_BULK_FRAME_BYTES;
    ArenaHeader(ArenaHeader) = ARENA_HEADER, MAX_BULK_FRAME_BYTES, validate;
    ChunkHeader(ChunkHeader) = CHUNK_HEADER, MAX_CONTROL_FRAME_BYTES, validate;
    PairHello(PairHello) = PAIR_HELLO, MAX_CONTROL_FRAME_BYTES;
    PairProof(PairProof) = PAIR_PROOF, MAX_CONTROL_FRAME_BYTES;
    PairConfirm(PairConfirm) = PAIR_CONFIRM, MAX_CONTROL_FRAME_BYTES;
    Heartbeat(Heartbeat) = HEARTBEAT, MAX_CONTROL_FRAME_BYTES;
}

fn check(what: &str, value: u64, max: u64) -> Result<(), ProtoError> {
    if value <= max { Ok(()) } else { Err(ProtoError::Validation(format!("{what} {value} exceeds {max}"))) }
}

impl SessionOffer {
    pub fn validate(&self) -> Result<(), ProtoError> {
        check("total_entries", self.total_entries, MAX_SESSION_ENTRIES)?;
        check("total_bytes", self.total_bytes, MAX_SESSION_BYTES)?;
        check("top_level_names", self.top_level_names.len() as u64, MAX_TOP_LEVEL_NAMES as u64)?;
        let Some(preview) = &self.preview else { return Ok(()) };
        let max =
            if preview.kind == preview_kind::TEXT_SNIPPET { MAX_PREVIEW_TEXT_BYTES } else { MAX_PREVIEW_JPEG_BYTES };
        check("preview", preview.data.len() as u64, max as u64)
    }
}

impl ArenaHeader {
    pub fn validate(&self) -> Result<(), ProtoError> {
        check("payload_bytes", self.payload_bytes.into(), ARENA_MAX_PAYLOAD.into())?;
        self.entries.iter().try_for_each(|entry| {
            check("arena entry end", u64::from(entry.offset) + u64::from(entry.len), self.payload_bytes.into())
        })
    }
}

impl ChunkHeader {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.chunk_len == 0 {
            return Err(ProtoError::Validation("empty chunk".into()));
        }
        check("chunk_len", self.chunk_len.into(), CHUNK_SIZE.into())
    }
}

impl ManifestPage {
    pub fn validate(&self) -> Result<(), ProtoError> {
        check("manifest page entries", self.entries.len() as u64, MAX_MANIFEST_PAGE_ENTRIES as u64)
    }
}

impl SessionCommitAck {
    pub fn validate(&self) -> Result<(), ProtoError> {
        check("rejected entries", self.rejected.len() as u64, MAX_REJECTED_ENTRIES as u64)
    }
}
