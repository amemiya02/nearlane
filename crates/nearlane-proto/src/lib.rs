//! What travels between devices, version 1.
//!
//! Each message is an envelope, `type | length | payload`. Types with the lowest bit set are
//! critical: whoever does not know them stops. Others are skipped. See [`frames`] for the rules
//! that keep versions compatible.

pub mod codes;
pub mod envelope;
pub mod frames;

pub use codes::*;
pub use envelope::*;
pub use frames::*;

/// Current protocol major version.
pub const PROTO_MAJOR: u16 = 1;
/// Current protocol minor version.
pub const PROTO_MINOR: u16 = 0;
/// Minimum supported protocol major version.
pub const MIN_SUPPORTED_PROTO_MAJOR: u16 = 1;

/// ALPN for regular Nearlane file/text/roster sessions.
pub const ALPN_TRANSFER: &[u8] = b"nearlane/1";
/// ALPN for QR / SAS device pairing sessions.
pub const ALPN_PAIR: &[u8] = b"nearlane-pair/1";

/// Default QUIC UDP listening port.
pub const DEFAULT_QUIC_PORT: u16 = 53318;

/// Control frame payload limit (256 KiB).
pub const MAX_CONTROL_FRAME_BYTES: usize = 256 * 1024;
/// Bulk frame (Manifest page, ArenaHeader, ResumeState page) limit (1 MiB).
pub const MAX_BULK_FRAME_BYTES: usize = 1024 * 1024;

/// Files strictly smaller than 512 KiB are packed into Arena batches.
pub const ARENA_FILE_THRESHOLD: u64 = 512 * 1024;
/// Maximum payload bytes per Arena batch (4 MiB).
pub const ARENA_MAX_PAYLOAD: u32 = 4 * 1024 * 1024;
/// Fixed chunk size for large files (4 MiB).
pub const CHUNK_SIZE: u32 = 4 * 1024 * 1024;

/// Maximum manifest entries per session (10,000,000).
pub const MAX_SESSION_ENTRIES: u64 = 10_000_000;
/// Maximum bytes per session (1 PiB). Keeps sums of sizes far away from overflowing.
pub const MAX_SESSION_BYTES: u64 = 1 << 50;
/// Maximum top-level display names in `SessionOffer`.
pub const MAX_TOP_LEVEL_NAMES: usize = 16;
/// Maximum explicit rejected entries in `SessionCommitAck`.
pub const MAX_REJECTED_ENTRIES: usize = 1000;
/// Maximum JPEG preview size (32 KiB).
pub const MAX_PREVIEW_JPEG_BYTES: usize = 32 * 1024;
/// Maximum text preview snippet size (256 bytes).
pub const MAX_PREVIEW_TEXT_BYTES: usize = 256;
/// Maximum entries per single ManifestPage to stay well under 1 MiB.
pub const MAX_MANIFEST_PAGE_ENTRIES: usize = 4096;

/// Capability flags carried in `Hello.caps`.
pub mod caps {
    // Bits 0 and 4 were announced up to version 0.1.4, for features that never worked.
    pub const RESUME: u64 = 1 << 1;
    pub const TEXT: u64 = 1 << 2;
    pub const ROSTER_SYNC: u64 = 1 << 3;

    pub const SUPPORTED: u64 = RESUME | TEXT | ROSTER_SYNC;
}

/// Unidirectional QUIC stream type tags.
pub mod stream_tag {
    pub const ARENA: u8 = 0x01;
    pub const CHUNK: u8 = 0x02;
    pub const MANIFEST: u8 = 0x03;
    pub const RESUME_STATE: u8 = 0x04;
    // 0x05 carried hash lists up to version 0.1.4.
}

/// Frame type registry. LSB == 1 means critical; LSB == 0 means non-critical (skippable).
pub mod frame_type {
    // Control & session frames (critical: odd)
    pub const HELLO: u64 = 0x01;
    pub const SESSION_OFFER: u64 = 0x03;
    pub const SESSION_VERDICT: u64 = 0x05;
    pub const FILE_SEAL: u64 = 0x07;
    pub const SESSION_COMMIT: u64 = 0x09;
    pub const SESSION_COMMIT_ACK: u64 = 0x0B;
    pub const CANCEL: u64 = 0x0D;
    pub const ERROR: u64 = 0x0F;
    pub const CHUNK_ACK: u64 = 0x11;
    pub const ARENA_ACK: u64 = 0x13;
    // 0x15, 0x17 and 0x19 were meant for connections over several networks, up to version 0.1.4.
    pub const ROSTER_UPDATE: u64 = 0x1B;
    pub const PRESENCE_KEY_UPDATE: u64 = 0x1D;
    pub const HASHLIST_REQUEST: u64 = 0x1F;

    // Stream page & header frames (critical: odd)
    pub const MANIFEST_PAGE: u64 = 0x21;
    pub const RESUME_STATE_PAGE: u64 = 0x23;
    // 0x25 carried hash lists up to version 0.1.4.
    pub const ARENA_HEADER: u64 = 0x27;
    pub const CHUNK_HEADER: u64 = 0x29;

    // Pairing frames under ALPN `nearlane-pair/1` (critical: odd)
    pub const PAIR_HELLO: u64 = 0x31;
    pub const PAIR_PROOF: u64 = 0x33;
    pub const PAIR_CONFIRM: u64 = 0x35;

    // Non-critical frames (even — unknown older peers skip by length)
    pub const HEARTBEAT: u64 = 0x02;
    // 0x04 was reserved but never sent.

    /// Returns true if the critical bit (LSB) is set.
    #[inline]
    pub const fn is_critical(ty: u64) -> bool {
        (ty & 1) == 1
    }
}

/// Compute the deterministic BLAKE3 root over a sequence of chunk hashes (`FileSeal.hashlist_root`).
pub fn compute_hashlist_root(chunk_hashes: &[[u8; 32]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for h in chunk_hashes {
        hasher.update(h);
    }
    *hasher.finalize().as_bytes()
}

/// Number of [`CHUNK_SIZE`] chunks in a file of `size` bytes.
pub fn chunk_count(size: u64) -> u32 {
    u32::try_from(size.div_ceil(u64::from(CHUNK_SIZE))).unwrap_or(u32::MAX)
}

/// Length of chunk `index` in a file of `size` bytes; zero past the end.
pub fn chunk_len(size: u64, index: u32) -> u64 {
    size.saturating_sub(u64::from(index) * u64::from(CHUNK_SIZE)).min(u64::from(CHUNK_SIZE))
}

/// Computes `SessionOffer.manifest_root` from the encoded manifest pages, in order.
#[derive(Default)]
pub struct ManifestHasher(blake3::Hasher);

impl ManifestHasher {
    pub fn add_page(&mut self, envelope: &[u8]) {
        self.0.update(&(envelope.len() as u64).to_le_bytes());
        self.0.update(envelope);
    }

    pub fn root(&self) -> [u8; 32] {
        *self.0.finalize().as_bytes()
    }
}
