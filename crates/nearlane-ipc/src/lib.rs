//! Local IPC Protocol, Platform-Hardened Endpoints, and C ABI Client Library (§4.4).
//!
//! - Reuses `nearlane-proto` frame envelope (`type: varint | length: varint | payload: postcard`)
//! - Supports current (`v1`) and previous (`v0`) IPC major versions via `IpcHello` negotiation
//! - Enforces peer UID verification (`LOCAL_PEERCRED` / `SO_PEERCRED` on Unix, current-user DACL on Windows)
//! - Exports C ABI (`nearlane_ipc.h`) so Swift, C++, and C# share a single protocol implementation

pub mod c_abi;
pub mod client;
pub mod endpoint;
pub mod protocol;
pub mod server;

pub use client::*;
pub use endpoint::*;
pub use protocol::*;
pub use server::*;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(#[from] nearlane_proto::ProtoError),
    #[error("core error: {0}")]
    Core(#[from] nearlane_core::CoreError),
    #[error("peer authentication failed: {0}")]
    Unauthorized(String),
    #[error("unsupported IPC major version {0}")]
    UnsupportedVersion(u16),
    #[error("RPC error: {0}")]
    Rpc(String),
}
