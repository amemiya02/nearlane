//! Complete finalized Wire Protocol v1 frame structs and typed envelope dispatcher.
//!
//! All structs strictly follow §5.7:
//! - Only append new fields at the end.
//! - Use `u16`/`u8` codes rather than native postcard enums for extensible types.
//! - Validate bounded sizes immediately after decoding to prevent allocation bombs.

use serde::{Deserialize, Serialize};

use crate::codes::*;
use crate::envelope::{ProtoError, RawEnvelope, decode_forward_compat, encode_envelope, handle_unknown_frame};
use crate::{
    ARENA_MAX_PAYLOAD, CHUNK_SIZE, MAX_BULK_FRAME_BYTES, MAX_CONTROL_FRAME_BYTES,
    MAX_HASHLIST_PAGE_ITEMS, MAX_MANIFEST_PAGE_ENTRIES, MAX_PREVIEW_JPEG_BYTES,
    MAX_PREVIEW_TEXT_BYTES, MAX_REJECTED_ENTRIES, MAX_SESSION_ENTRIES, MAX_TOP_LEVEL_NAMES,
    frame_type,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub proto_major: u16,
    pub proto_minor: u16,
    pub caps: u64,
    pub link_id: [u8; 16],
    pub device_name: String,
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
pub struct FileHashListPage {
    pub transfer_id: [u8; 16],
    pub file_index: u32,
    pub start_chunk: u32,
    pub is_last: bool,
    pub hashes: Vec<[u8; 32]>,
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
pub struct PathAttach {
    pub link_id: [u8; 16],
    pub path_id: u32,
    /// `HMAC-BLAKE3(primary_tls_exporter, secondary_tls_exporter)` (§5.3).
    pub binding_proof: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathDown {
    pub link_id: [u8; 16],
    pub path_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlResume {
    pub link_id: [u8; 16],
    pub last_acked_ctrl_seq: u64,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairProof {
    /// For QR pairing: the 128-bit one-time token from the QR payload.
    /// For SAS numeric pairing: empty or zeroed (authenticated via TLS exporter SAS).
    pub one_time_token: [u8; 16],
    pub accepted: bool,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathProbe {
    pub path_id: u32,
    pub seq: u64,
    pub is_reply: bool,
}

/// Decoded high-level wire frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireFrame {
    Hello(Hello),
    SessionOffer(SessionOffer),
    SessionVerdict(SessionVerdict),
    FileSeal(FileSeal),
    SessionCommit(SessionCommit),
    SessionCommitAck(SessionCommitAck),
    Cancel(Cancel),
    Error(ErrorFrame),
    ChunkAck(ChunkAck),
    ArenaAck(ArenaAck),
    PathAttach(PathAttach),
    PathDown(PathDown),
    ControlResume(ControlResume),
    RosterUpdate(RosterUpdate),
    PresenceKeyUpdate(PresenceKeyUpdate),
    HashListRequest(HashListRequest),
    ManifestPage(ManifestPage),
    ResumeStatePage(ResumeStatePage),
    FileHashListPage(FileHashListPage),
    ArenaHeader(ArenaHeader),
    ChunkHeader(ChunkHeader),
    PairHello(PairHello),
    PairProof(PairProof),
    PairConfirm(PairConfirm),
    Heartbeat(Heartbeat),
    PathProbe(PathProbe),
    /// Unknown non-critical frame cleanly skipped per §5.4.
    UnknownNonCritical { frame_type: u64, payload_len: usize },
}

impl SessionOffer {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.total_entries > MAX_SESSION_ENTRIES {
            return Err(ProtoError::Validation(format!(
                "total_entries {} exceeds max {}",
                self.total_entries, MAX_SESSION_ENTRIES
            )));
        }
        if self.top_level_names.len() > MAX_TOP_LEVEL_NAMES {
            return Err(ProtoError::Validation(format!(
                "top_level_names count {} exceeds max {}",
                self.top_level_names.len(),
                MAX_TOP_LEVEL_NAMES
            )));
        }
        if let Some(p) = &self.preview {
            let max = match p.kind {
                preview_kind::JPEG => MAX_PREVIEW_JPEG_BYTES,
                preview_kind::TEXT_SNIPPET => MAX_PREVIEW_TEXT_BYTES,
                _ => MAX_PREVIEW_JPEG_BYTES,
            };
            if p.data.len() > max {
                return Err(ProtoError::Validation(format!(
                    "preview size {} exceeds limit {}",
                    p.data.len(),
                    max
                )));
            }
        }
        Ok(())
    }
}

impl ArenaHeader {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.payload_bytes > ARENA_MAX_PAYLOAD {
            return Err(ProtoError::Validation(format!(
                "arena payload_bytes {} exceeds max {}",
                self.payload_bytes, ARENA_MAX_PAYLOAD
            )));
        }
        for e in &self.entries {
            let end = e
                .offset
                .checked_add(e.len)
                .ok_or_else(|| ProtoError::Validation("arena entry offset overflow".into()))?;
            if end > self.payload_bytes {
                return Err(ProtoError::Validation(format!(
                    "arena entry [{}, {}) exceeds payload_bytes {}",
                    e.offset, end, self.payload_bytes
                )));
            }
        }
        Ok(())
    }
}

impl ChunkHeader {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.chunk_len == 0 || self.chunk_len > CHUNK_SIZE {
            return Err(ProtoError::Validation(format!(
                "chunk_len {} out of range 1..={}",
                self.chunk_len, CHUNK_SIZE
            )));
        }
        Ok(())
    }
}

impl ManifestPage {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.entries.len() > MAX_MANIFEST_PAGE_ENTRIES {
            return Err(ProtoError::Validation(format!(
                "manifest page entries {} exceeds max {}",
                self.entries.len(),
                MAX_MANIFEST_PAGE_ENTRIES
            )));
        }
        Ok(())
    }
}

impl FileHashListPage {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.hashes.len() > MAX_HASHLIST_PAGE_ITEMS {
            return Err(ProtoError::Validation(format!(
                "hashlist page items {} exceeds max {}",
                self.hashes.len(),
                MAX_HASHLIST_PAGE_ITEMS
            )));
        }
        Ok(())
    }
}

impl SessionCommitAck {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.rejected.len() > MAX_REJECTED_ENTRIES {
            return Err(ProtoError::Validation(format!(
                "rejected list {} exceeds max {}",
                self.rejected.len(),
                MAX_REJECTED_ENTRIES
            )));
        }
        Ok(())
    }
}

impl WireFrame {
    pub fn frame_type_id(&self) -> u64 {
        match self {
            WireFrame::Hello(_) => frame_type::HELLO,
            WireFrame::SessionOffer(_) => frame_type::SESSION_OFFER,
            WireFrame::SessionVerdict(_) => frame_type::SESSION_VERDICT,
            WireFrame::FileSeal(_) => frame_type::FILE_SEAL,
            WireFrame::SessionCommit(_) => frame_type::SESSION_COMMIT,
            WireFrame::SessionCommitAck(_) => frame_type::SESSION_COMMIT_ACK,
            WireFrame::Cancel(_) => frame_type::CANCEL,
            WireFrame::Error(_) => frame_type::ERROR,
            WireFrame::ChunkAck(_) => frame_type::CHUNK_ACK,
            WireFrame::ArenaAck(_) => frame_type::ARENA_ACK,
            WireFrame::PathAttach(_) => frame_type::PATH_ATTACH,
            WireFrame::PathDown(_) => frame_type::PATH_DOWN,
            WireFrame::ControlResume(_) => frame_type::CONTROL_RESUME,
            WireFrame::RosterUpdate(_) => frame_type::ROSTER_UPDATE,
            WireFrame::PresenceKeyUpdate(_) => frame_type::PRESENCE_KEY_UPDATE,
            WireFrame::HashListRequest(_) => frame_type::HASHLIST_REQUEST,
            WireFrame::ManifestPage(_) => frame_type::MANIFEST_PAGE,
            WireFrame::ResumeStatePage(_) => frame_type::RESUME_STATE_PAGE,
            WireFrame::FileHashListPage(_) => frame_type::FILE_HASHLIST_PAGE,
            WireFrame::ArenaHeader(_) => frame_type::ARENA_HEADER,
            WireFrame::ChunkHeader(_) => frame_type::CHUNK_HEADER,
            WireFrame::PairHello(_) => frame_type::PAIR_HELLO,
            WireFrame::PairProof(_) => frame_type::PAIR_PROOF,
            WireFrame::PairConfirm(_) => frame_type::PAIR_CONFIRM,
            WireFrame::Heartbeat(_) => frame_type::HEARTBEAT,
            WireFrame::PathProbe(_) => frame_type::PATH_PROBE,
            WireFrame::UnknownNonCritical { frame_type, .. } => *frame_type,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        match self {
            WireFrame::Hello(v) => encode_envelope(frame_type::HELLO, v, MAX_CONTROL_FRAME_BYTES),
            WireFrame::SessionOffer(v) => {
                v.validate()?;
                encode_envelope(frame_type::SESSION_OFFER, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::SessionVerdict(v) => {
                encode_envelope(frame_type::SESSION_VERDICT, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::FileSeal(v) => {
                encode_envelope(frame_type::FILE_SEAL, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::SessionCommit(v) => {
                encode_envelope(frame_type::SESSION_COMMIT, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::SessionCommitAck(v) => {
                v.validate()?;
                encode_envelope(frame_type::SESSION_COMMIT_ACK, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::Cancel(v) => encode_envelope(frame_type::CANCEL, v, MAX_CONTROL_FRAME_BYTES),
            WireFrame::Error(v) => encode_envelope(frame_type::ERROR, v, MAX_CONTROL_FRAME_BYTES),
            WireFrame::ChunkAck(v) => {
                encode_envelope(frame_type::CHUNK_ACK, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::ArenaAck(v) => {
                encode_envelope(frame_type::ARENA_ACK, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PathAttach(v) => {
                encode_envelope(frame_type::PATH_ATTACH, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PathDown(v) => {
                encode_envelope(frame_type::PATH_DOWN, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::ControlResume(v) => {
                encode_envelope(frame_type::CONTROL_RESUME, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::RosterUpdate(v) => {
                encode_envelope(frame_type::ROSTER_UPDATE, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PresenceKeyUpdate(v) => {
                encode_envelope(frame_type::PRESENCE_KEY_UPDATE, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::HashListRequest(v) => {
                encode_envelope(frame_type::HASHLIST_REQUEST, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::ManifestPage(v) => {
                v.validate()?;
                encode_envelope(frame_type::MANIFEST_PAGE, v, MAX_BULK_FRAME_BYTES)
            }
            WireFrame::ResumeStatePage(v) => {
                encode_envelope(frame_type::RESUME_STATE_PAGE, v, MAX_BULK_FRAME_BYTES)
            }
            WireFrame::FileHashListPage(v) => {
                v.validate()?;
                encode_envelope(frame_type::FILE_HASHLIST_PAGE, v, MAX_BULK_FRAME_BYTES)
            }
            WireFrame::ArenaHeader(v) => {
                v.validate()?;
                encode_envelope(frame_type::ARENA_HEADER, v, MAX_BULK_FRAME_BYTES)
            }
            WireFrame::ChunkHeader(v) => {
                v.validate()?;
                encode_envelope(frame_type::CHUNK_HEADER, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PairHello(v) => {
                encode_envelope(frame_type::PAIR_HELLO, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PairProof(v) => {
                encode_envelope(frame_type::PAIR_PROOF, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PairConfirm(v) => {
                encode_envelope(frame_type::PAIR_CONFIRM, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::Heartbeat(v) => {
                encode_envelope(frame_type::HEARTBEAT, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::PathProbe(v) => {
                encode_envelope(frame_type::PATH_PROBE, v, MAX_CONTROL_FRAME_BYTES)
            }
            WireFrame::UnknownNonCritical { .. } => {
                Err(ProtoError::Encode("cannot re-encode unknown frame".into()))
            }
        }
    }

    pub fn decode(raw: RawEnvelope) -> Result<Self, ProtoError> {
        let p = &raw.payload;
        match raw.frame_type {
            frame_type::HELLO => Ok(WireFrame::Hello(decode_forward_compat(p)?)),
            frame_type::SESSION_OFFER => {
                let v: SessionOffer = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::SessionOffer(v))
            }
            frame_type::SESSION_VERDICT => Ok(WireFrame::SessionVerdict(decode_forward_compat(p)?)),
            frame_type::FILE_SEAL => Ok(WireFrame::FileSeal(decode_forward_compat(p)?)),
            frame_type::SESSION_COMMIT => Ok(WireFrame::SessionCommit(decode_forward_compat(p)?)),
            frame_type::SESSION_COMMIT_ACK => {
                let v: SessionCommitAck = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::SessionCommitAck(v))
            }
            frame_type::CANCEL => Ok(WireFrame::Cancel(decode_forward_compat(p)?)),
            frame_type::ERROR => Ok(WireFrame::Error(decode_forward_compat(p)?)),
            frame_type::CHUNK_ACK => Ok(WireFrame::ChunkAck(decode_forward_compat(p)?)),
            frame_type::ARENA_ACK => Ok(WireFrame::ArenaAck(decode_forward_compat(p)?)),
            frame_type::PATH_ATTACH => Ok(WireFrame::PathAttach(decode_forward_compat(p)?)),
            frame_type::PATH_DOWN => Ok(WireFrame::PathDown(decode_forward_compat(p)?)),
            frame_type::CONTROL_RESUME => Ok(WireFrame::ControlResume(decode_forward_compat(p)?)),
            frame_type::ROSTER_UPDATE => Ok(WireFrame::RosterUpdate(decode_forward_compat(p)?)),
            frame_type::PRESENCE_KEY_UPDATE => {
                Ok(WireFrame::PresenceKeyUpdate(decode_forward_compat(p)?))
            }
            frame_type::HASHLIST_REQUEST => {
                Ok(WireFrame::HashListRequest(decode_forward_compat(p)?))
            }
            frame_type::MANIFEST_PAGE => {
                let v: ManifestPage = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::ManifestPage(v))
            }
            frame_type::RESUME_STATE_PAGE => {
                Ok(WireFrame::ResumeStatePage(decode_forward_compat(p)?))
            }
            frame_type::FILE_HASHLIST_PAGE => {
                let v: FileHashListPage = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::FileHashListPage(v))
            }
            frame_type::ARENA_HEADER => {
                let v: ArenaHeader = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::ArenaHeader(v))
            }
            frame_type::CHUNK_HEADER => {
                let v: ChunkHeader = decode_forward_compat(p)?;
                v.validate()?;
                Ok(WireFrame::ChunkHeader(v))
            }
            frame_type::PAIR_HELLO => Ok(WireFrame::PairHello(decode_forward_compat(p)?)),
            frame_type::PAIR_PROOF => Ok(WireFrame::PairProof(decode_forward_compat(p)?)),
            frame_type::PAIR_CONFIRM => Ok(WireFrame::PairConfirm(decode_forward_compat(p)?)),
            frame_type::HEARTBEAT => Ok(WireFrame::Heartbeat(decode_forward_compat(p)?)),
            frame_type::PATH_PROBE => Ok(WireFrame::PathProbe(decode_forward_compat(p)?)),
            other => {
                handle_unknown_frame(other)?;
                Ok(WireFrame::UnknownNonCritical {
                    frame_type: other,
                    payload_len: p.len(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{decode_envelope_slice, encode_raw_envelope};
    use proptest::prelude::*;

    #[test]
    fn roundtrip_hello_and_trailing_fields_ignored() {
        let hello = Hello {
            proto_major: 1,
            proto_minor: 0,
            caps: crate::caps::DEFAULT_V1,
            link_id: [7u8; 16],
            device_name: "MacBook Pro".into(),
        };
        let mut payload = postcard::to_allocvec(&hello).unwrap();
        // Append hypothetical v1.1 future trailing fields
        payload.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF, 42]);
        let raw_bytes =
            encode_raw_envelope(frame_type::HELLO, &payload, MAX_CONTROL_FRAME_BYTES).unwrap();
        let (env, consumed) = decode_envelope_slice(&raw_bytes, MAX_CONTROL_FRAME_BYTES).unwrap();
        assert_eq!(consumed, raw_bytes.len());
        let decoded = WireFrame::decode(env).unwrap();
        assert_eq!(decoded, WireFrame::Hello(hello));
    }

    #[test]
    fn unknown_critical_vs_non_critical() {
        // Non-critical even frame type 0xFE -> skipped
        let bytes = encode_raw_envelope(0xFE, &[1, 2, 3, 4], MAX_CONTROL_FRAME_BYTES).unwrap();
        let (env, _) = decode_envelope_slice(&bytes, MAX_CONTROL_FRAME_BYTES).unwrap();
        assert_eq!(
            WireFrame::decode(env).unwrap(),
            WireFrame::UnknownNonCritical {
                frame_type: 0xFE,
                payload_len: 4
            }
        );

        // Critical odd frame type 0xFF -> error
        let bytes = encode_raw_envelope(0xFF, &[1, 2], MAX_CONTROL_FRAME_BYTES).unwrap();
        let (env, _) = decode_envelope_slice(&bytes, MAX_CONTROL_FRAME_BYTES).unwrap();
        let err = WireFrame::decode(env).unwrap_err();
        assert!(matches!(err, ProtoError::UnknownCriticalFrame(0xFF)));
    }

    #[test]
    fn rejects_oversized_declared_length_without_allocation() {
        let mut raw = Vec::new();
        crate::envelope::encode_varint(frame_type::HELLO, &mut raw);
        // Declare 512 GiB frame!
        crate::envelope::encode_varint(512u64 * 1024 * 1024 * 1024, &mut raw);
        let err = decode_envelope_slice(&raw, MAX_CONTROL_FRAME_BYTES).unwrap_err();
        assert!(matches!(err, ProtoError::FrameTooLarge { .. }));
    }

    #[test]
    fn validates_arena_bounds() {
        let bad = ArenaHeader {
            transfer_id: [1; 16],
            arena_seq: 0,
            payload_bytes: 100,
            batch_hash: [0; 32],
            entries: vec![ArenaEntry {
                file_index: 0,
                offset: 90,
                len: 20,
            }],
        };
        assert!(bad.validate().is_err());
    }

    proptest! {
        #[test]
        fn fuzz_never_panics_on_arbitrary_bytes(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            if let Ok((env, _)) = decode_envelope_slice(&data, MAX_CONTROL_FRAME_BYTES) {
                let _ = WireFrame::decode(env);
            }
        }
    }
}
