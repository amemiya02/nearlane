//! Nearlane QUIC Multi-Path Transport, Chunk Scheduler, and Streaming Transfer Engine (§5.3–5.6).

pub mod endpoint;
pub mod link;
pub mod scheduler;
pub mod transfer;

pub use endpoint::*;
pub use link::*;
pub use scheduler::*;
pub use transfer::*;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("identity error: {0}")]
    Identity(#[from] nearlane_identity::IdentityError),
    #[error("protocol error: {0}")]
    Proto(#[from] nearlane_proto::ProtoError),
    #[error("storage error: {0}")]
    Storage(#[from] nearlane_storage::StorageError),
    #[error("QUIC connect error: {0}")]
    Connect(#[from] quinn::ConnectError),
    #[error("QUIC connection error: {0}")]
    Connection(#[from] quinn::ConnectionError),
    #[error("QUIC write error: {0}")]
    Write(#[from] quinn::WriteError),
    #[error("QUIC stream closed: {0}")]
    ClosedStream(#[from] quinn::ClosedStream),
    #[error("QUIC read error: {0}")]
    Read(#[from] quinn::ReadExactError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TLS exporter failed")]
    TlsExporter,
    #[error("peer rejected transfer with verdict code {code} (missing_bytes={missing_bytes})")]
    VerdictRejected { code: u16, missing_bytes: u64 },
    #[error("peer sent error frame code={code}: {detail}")]
    RemoteError { code: u16, detail: String },
    #[error("transfer cancelled (reason={reason})")]
    Cancelled { reason: u16 },
    #[error("path binding verification failed: {0}")]
    PathBindingFailed(String),
    #[error("no live paths available")]
    NoLivePaths,
    #[error("transfer timed out: {0}")]
    Timeout(String),
}
