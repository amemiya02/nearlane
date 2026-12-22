//! Moving files and text between two devices over one mutually authenticated QUIC connection.
//!
//! - [`Endpoint`] dials and listens, [`PeerLink`] is a connection with its control channel.
//! - [`OutgoingTransfer`] describes what to send; [`send_transfer`] and [`receive_transfer`] run
//!   the two sides.

mod endpoint;
mod link;
mod network;
mod progress;
mod receive;
mod send;
mod source;

pub use endpoint::Endpoint;
pub use link::{PeerLink, peer_key, sas_code};
pub use network::{LocalAddress, is_local, local_addresses, vpn_is_active};
pub use progress::{CancelHandle, CancelSignal, Phase, TransferProgress, cancellation};
pub use receive::{Destination, Received, receive_transfer, reject_offer};
pub use send::send_transfer;
pub use source::{OutgoingTransfer, Skipped};

use std::path::PathBuf;
use std::time::Duration;

use nearlane_proto::{Cancel, ErrorFrame, Heartbeat, WireFrame, cancel_reason, error_code, verdict_code};
use nearlane_storage::StorageError;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, TransportError>;

#[derive(Debug, Error)]
pub enum TransportError {
    /// No answer, or nothing there to answer.
    #[error("could not reach the device: {0}")]
    Unreachable(String),
    /// The device that answered does not hold the expected key.
    #[error("the device that answered is not the one expected")]
    IdentityMismatch,
    #[error("connection lost: {0}")]
    ConnectionLost(String),
    #[error("the other device declined (verdict {code})")]
    Declined { code: u16, missing_bytes: u64 },
    #[error("cancelled (reason {reason})")]
    Cancelled { reason: u16, by_peer: bool },
    #[error("the other device reported error {code}: {detail}")]
    Remote { code: u16, detail: String },
    #[error("no progress for {0} seconds")]
    Stalled(u64),
    #[error("changed while being sent: {}", .0.display())]
    SourceChanged(PathBuf),
    #[error("could not read {}: {err}", path.display())]
    SourceUnreadable { path: PathBuf, err: std::io::Error },
    #[error("nothing to send")]
    NothingToSend,
    #[error("text is too long to send as a message")]
    TextTooLong,
    #[error("protocol violation: {0}")]
    Protocol(String),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Identity(#[from] nearlane_identity::IdentityError),
    #[error("local network error: {0}")]
    Io(#[from] std::io::Error),
}

impl TransportError {
    /// What to tell the peer about this failure, if it does not already know.
    fn notice(&self, transfer_id: [u8; 16]) -> Option<WireFrame> {
        let code = match self {
            Self::Cancelled { reason, by_peer: false } => {
                return Some(WireFrame::Cancel(Cancel { transfer_id, reason: *reason }));
            }
            Self::SourceChanged(_) => error_code::SOURCE_CHANGED,
            Self::SourceUnreadable { .. } => error_code::SOURCE_UNREADABLE,
            Self::Storage(StorageError::QuotaExceeded(_)) => error_code::QUOTA_EXCEEDED,
            Self::Storage(StorageError::IntegrityMismatch(_) | StorageError::Incomplete { .. }) => {
                error_code::HASH_MISMATCH
            }
            Self::Storage(_) | Self::Io(_) => error_code::STORAGE_FAILED,
            Self::Stalled(_) => error_code::SESSION_TIMEOUT,
            Self::Protocol(_) => error_code::PROTOCOL_VIOLATION,
            _ => return None,
        };
        // Local paths stay local: the peer only learns the kind of failure.
        let detail = match self {
            Self::SourceChanged(_) => "source file changed".into(),
            Self::SourceUnreadable { .. } => "source file cannot be read".into(),
            other => other.to_string(),
        };
        Some(WireFrame::Error(ErrorFrame { code, transfer_id: Some(transfer_id), detail }))
    }

    /// Whether what the receiver has staged can never be completed.
    fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Cancelled { reason: cancel_reason::USER_CANCELLED, .. }
                | Self::Remote { code: error_code::SOURCE_CHANGED, .. }
        )
    }
}

impl From<quinn::ConnectionError> for TransportError {
    fn from(err: quinn::ConnectionError) -> Self {
        Self::ConnectionLost(err.to_string())
    }
}

macro_rules! connection_lost {
    ($($error:ty),*) => {$(
        impl From<$error> for TransportError {
            fn from(err: $error) -> Self {
                Self::ConnectionLost(err.to_string())
            }
        }
    )*};
}
connection_lost!(quinn::WriteError, quinn::ClosedStream, quinn::ReadExactError);

impl From<nearlane_proto::ProtoError> for TransportError {
    fn from(err: nearlane_proto::ProtoError) -> Self {
        use nearlane_proto::ProtoError;
        match err {
            ProtoError::Io(_) | ProtoError::UnexpectedEof => Self::ConnectionLost(err.to_string()),
            other => Self::Protocol(other.to_string()),
        }
    }
}

/// Run blocking file work off the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|err| TransportError::Io(std::io::Error::other(err)))
}

async fn within<T>(limit: Duration, step: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, step).await.unwrap_or(Err(TransportError::Stalled(limit.as_secs())))
}

/// How often to tell the peer that this side is still there. Up to 0.1.4, receivers give up after
/// 30 seconds without hearing anything.
const HEARTBEAT: Duration = Duration::from_secs(10);

fn heartbeat() -> WireFrame {
    WireFrame::Heartbeat(Heartbeat { seq: 0, timestamp_ms: 0 })
}

/// How long an explanation may arrive after the streams it is about.
const EXPLANATION_TIMEOUT: Duration = Duration::from_secs(2);

/// Streams break as soon as the peer stops, which may be before the control frame that says why.
/// Mistaking a decision for a bad connection would make the sender try again.
async fn explained(link: &PeerLink, err: TransportError) -> TransportError {
    if !matches!(err, TransportError::ConnectionLost(_)) {
        return err;
    }
    let explanation = async {
        while let Ok(frame) = link.recv().await {
            let reason = unexpected(frame);
            if !matches!(reason, TransportError::Protocol(_)) {
                return Some(reason);
            }
        }
        None
    };
    tokio::time::timeout(EXPLANATION_TIMEOUT, explanation).await.ok().flatten().unwrap_or(err)
}

/// The error for a control frame that ends or breaks the current step.
fn unexpected(frame: WireFrame) -> TransportError {
    match frame {
        WireFrame::Cancel(c) => TransportError::Cancelled { reason: c.reason, by_peer: true },
        WireFrame::Error(e) => TransportError::Remote { code: e.code, detail: e.detail },
        // Accepted before, but by now its disk is full.
        WireFrame::SessionVerdict(v) if v.code != verdict_code::ACCEPTED => {
            TransportError::Declined { code: v.code, missing_bytes: v.missing_bytes }
        }
        other => TransportError::Protocol(format!("unexpected {} frame", other.name())),
    }
}
