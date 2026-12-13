//! Numeric extensible protocol codes (`u16` / `u8`) per §5.7.
//! Native postcard enums are forbidden for extensible protocol fields.

/// `SessionOffer.kind`
pub mod transfer_kind {
    pub const FILE: u16 = 1;
    pub const TEXT: u16 = 2;
    pub const CLIPBOARD: u16 = 3;
}

/// `SessionVerdict.code`
pub mod verdict_code {
    pub const ACCEPTED: u16 = 1;
    pub const DECLINED: u16 = 2;
    pub const INSUFFICIENT_SPACE: u16 = 3;
    pub const FILE_TOO_LARGE: u16 = 4;
    pub const BUSY: u16 = 5;
    pub const RATE_LIMITED: u16 = 6;
    pub const BLOCKED: u16 = 7;
}

/// `ManifestEntry.kind`
pub mod entry_kind {
    pub const DIRECTORY: u8 = 1;
    pub const SMALL_FILE: u8 = 2;
    pub const LARGE_FILE: u8 = 3;
}

/// `Preview.kind`
pub mod preview_kind {
    pub const JPEG: u16 = 1;
    pub const TEXT_SNIPPET: u16 = 2;
}

/// `Cancel.reason`
pub mod cancel_reason {
    pub const USER_CANCELLED: u16 = 1;
    pub const SUPERSEDED: u16 = 2;
    pub const PROCESS_EXIT: u16 = 3;
}

/// `RejectedEntry.reason`
pub mod reject_reason {
    pub const PATH_INVALID: u16 = 1;
    pub const PATH_COLLISION: u16 = 2;
    pub const SYMLINK_DISALLOWED: u16 = 3;
    pub const STORAGE_WRITE_ERROR: u16 = 4;
    pub const QUOTA_EXCEEDED: u16 = 5;
}

/// `Error.code` — split into session-level (100..199) and link-level (200..299) per §5.4.
pub mod error_code {
    // Session-level: terminates only the referenced transfer session; link stays open.
    pub const QUOTA_EXCEEDED: u16 = 100;
    pub const STORAGE_FAILED: u16 = 101;
    pub const HASH_MISMATCH: u16 = 102;
    pub const INVALID_MANIFEST: u16 = 103;
    pub const SESSION_TIMEOUT: u16 = 104;

    // Link-level: closes the entire multi-path link after sending Error.
    pub const PROTOCOL_VIOLATION: u16 = 200;
    pub const UNSUPPORTED_VERSION: u16 = 201;
    pub const UNKNOWN_CRITICAL_FRAME: u16 = 202;
    pub const UNAUTHORIZED: u16 = 203;
    pub const FRAME_TOO_LARGE: u16 = 204;
    pub const PATH_BINDING_FAILED: u16 = 205;

    #[inline]
    pub const fn is_link_level(code: u16) -> bool {
        code >= 200
    }

    #[inline]
    pub const fn is_session_level(code: u16) -> bool {
        code >= 100 && code < 200
    }
}

/// `PairHello.mode`
pub mod pair_mode {
    pub const QR_PINNED: u16 = 1;
    pub const SAS_NUMERIC: u16 = 2;
}

/// Stable message codes emitted by core/daemon to UI layers for localized rendering (§10.6).
pub mod msg_code {
    pub const INSUFFICIENT_SPACE: u16 = 1001;
    pub const FILE_TOO_LARGE: u16 = 1002;
    pub const DECLINED: u16 = 1003;
    pub const BUSY: u16 = 1004;
    pub const PROTOCOL_VERSION_MISMATCH: u16 = 1005;
    pub const UNAUTHORIZED: u16 = 1006;
    pub const QUOTA_EXCEEDED: u16 = 1007;
    pub const STORAGE_IO: u16 = 1008;
    pub const PATH_REJECTED: u16 = 1009;
    pub const SOURCE_CHANGED: u16 = 1010;
    pub const DB_NEWER_VERSION: u16 = 1011;
    pub const PAIR_WINDOW_EXPIRED: u16 = 1012;
    pub const PAIR_WINDOW_LOCKED: u16 = 1013;
    pub const FLEET_MEMBER_ADDED: u16 = 2001;
    pub const FLEET_MEMBER_REVOKED: u16 = 2002;
    pub const GUEST_OFFER_RECEIVED: u16 = 2003;
}
