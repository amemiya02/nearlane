//! Nearlane Core Business Orchestration Engine (§4–§10).
//!
//! Coordinates identity, Fleet roster, discovery, multi-path QUIC transport, atomic storage,
//! versioned `redb` state store, offline queue, receiver-side routing & Guest rate limiting,
//! Link Doctor, redacted ring-buffer diagnostics, and shared Fluent i18n rendering.

pub mod diagnostics;
pub mod engine;
pub mod i18n;
pub mod policy;
pub mod queue;
pub mod store;

pub use diagnostics::*;
pub use engine::*;
pub use i18n::*;
pub use policy::*;
pub use queue::*;
pub use store::*;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("database schema version {found} is newer than supported version {supported}")]
    DbNewerVersion { found: u32, supported: u32 },
    #[error("database error: {0}")]
    Db(String),
    #[error("identity error: {0}")]
    Identity(#[from] nearlane_identity::IdentityError),
    #[error("discovery error: {0}")]
    Discovery(#[from] nearlane_discovery::DiscoveryError),
    #[error("transport error: {0}")]
    Transport(#[from] nearlane_transport::TransportError),
    #[error("storage error: {0}")]
    Storage(#[from] nearlane_storage::StorageError),
    #[error("protocol error: {0}")]
    Proto(#[from] nearlane_proto::ProtoError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("invalid operation: {0}")]
    Invalid(String),
}
