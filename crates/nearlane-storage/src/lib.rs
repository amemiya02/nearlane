//! Nearlane Storage Engine & Security Hardening (§6.1–6.7).
//!
//! Guarantees two distinct properties (§1.1 #4):
//! - **Atomicity** (all platforms, all faults): files appear at final paths only after complete
//!   receipt and BLAKE3 verification; writes never escape the destination root.
//! - **Power-loss Durability** (native filesystems): before `SessionCommitAck` is sent, all data
//!   is flushed to storage media (`syncfs` / `fsync` + `F_FULLFSYNC` / `FlushFileBuffers`),
//!   journal transitions to `SYNCED`, top-level entries are atomically renamed with `RENAME_EXCL` /
//!   `RENAME_NOREPLACE`, and crash recovery finishes any interrupted commit.

pub mod path_rules;
pub mod quarantine;
pub mod safe_io;
pub mod session;

pub use path_rules::*;
pub use quarantine::*;
pub use safe_io::*;
pub use session::*;
