//! What apps can ask the engine and what it tells them. Every app uses exactly this, as JSON.
//!
//! The engine never sends text meant for people. Apps turn the codes into words.

use std::path::PathBuf;

use nearlane_discovery::{Problem, Visibility};
use nearlane_proto::{cancel_reason, error_code, verdict_code};
use nearlane_storage::StorageError;
use nearlane_transport::{LocalAddress, TransportError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    /// Returns the current [`Snapshot`].
    Snapshot,
    /// Returns the [`Snapshot`] once its revision is not `revision`, or after a while anyway.
    Wait {
        revision: u64,
    },

    /// Returns `{"id"}` of the new transfer at once. `to` is a device's id, its name, its
    /// address, or `id@address` for an own device that cannot be found on its own.
    Send {
        to: String,
        paths: Vec<PathBuf>,
        /// Links inside of folders are skipped otherwise. Those in `paths` never are.
        #[serde(default)]
        follow_symlinks: bool,
    },
    /// Like `send`, for a message that the receiver shows instead of storing.
    SendText {
        to: String,
        text: String,
    },
    CancelTransfer {
        id: String,
    },
    RetryTransfer {
        id: String,
    },
    /// Forgets a transfer that is over. Files stay where they are.
    DismissTransfer {
        id: String,
    },
    /// Forgets all transfers that are over.
    ClearTransfers,
    DismissText {
        id: String,
    },

    /// Answers an [`Approval`].
    Answer {
        id: String,
        accept: bool,
        /// Also turns down everything this device asks from now on.
        #[serde(default)]
        block: bool,
    },

    /// Shows an invitation for another device to scan. Returns it as `{"uri"}`.
    PairOpen,
    /// Pairs with the device whose invitation was scanned.
    PairJoin {
        uri: String,
    },
    /// Pairs with a nearby device after both people compared a code.
    PairRequest {
        to: String,
    },
    /// The code shown here and on the other device are the same.
    PairConfirm,
    /// Ends pairing, whatever its state.
    PairCancel,
    /// The device no longer belongs to the user.
    RemoveDevice {
        id: String,
    },

    SetName {
        name: String,
    },
    SetVisibility {
        visibility: Visibility,
    },
    SetReceiveDir {
        path: PathBuf,
    },
    /// Writes a report without names, paths or contents.
    ExportDiagnostics {
        path: PathBuf,
    },
}

/// Everything an app shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Grows with every change, and starts anywhere.
    pub revision: u64,
    pub version: String,
    pub this_device: ThisDevice,
    /// The user's own devices, then strangers nearby.
    pub devices: Vec<Device>,
    pub approvals: Vec<Approval>,
    /// Newest first.
    pub transfers: Vec<Transfer>,
    /// Newest first. Never stored on disk.
    pub texts: Vec<ReceivedText>,
    pub pairing: Pairing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThisDevice {
    pub id: String,
    pub name: String,
    pub visibility: Visibility,
    pub receive_dir: PathBuf,
    pub port: u16,
    /// Empty without a network.
    pub addresses: Vec<LocalAddress>,
    pub vpn_active: bool,
    /// Why nearby devices cannot be found, if so.
    pub discovery_error: Option<ApiError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// One of the user's own devices. Sending between those needs no approval.
    pub trusted: bool,
    pub online: bool,
    pub address: Option<String>,
}

/// Something only the user can decide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub kind: ApprovalKind,
    pub peer_name: String,
    /// Both devices show the same code unless somebody sits in between. Empty if the other device
    /// runs version 0.1.4 or older, whose codes prove nothing.
    pub code: String,
    pub items: Vec<String>,
    pub entries_total: u64,
    pub bytes_total: u64,
    /// Some of the items are programs.
    pub has_executable: bool,
    /// The beginning of a message.
    pub text: Option<String>,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    Files,
    Text,
    Pairing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub direction: Direction,
    pub kind: TransferKind,
    pub peer_id: String,
    pub peer_name: String,
    pub trusted: bool,
    pub status: Status,
    /// Why it failed, or why it is waiting to try again.
    pub error: Option<ApiError>,
    /// Names of what was sent, not counting what is inside folders. Long lists are cut.
    pub items: Vec<String>,
    pub entries_done: u64,
    pub entries_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub bytes_per_sec: u64,
    /// Entries the receiver could not store.
    pub rejected: u64,
    /// Entries the sender could not send.
    pub skipped: u64,
    /// Where received items ended up.
    pub saved: Vec<PathBuf>,
    /// For a stranger, who is asked to compare it, unless their version is 0.1.4 or older.
    pub code: Option<String>,
    pub can_retry: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferKind {
    Files,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Starts by itself, once the device is back or another transfer is done.
    Queued,
    Connecting,
    /// The other person has to accept.
    Waiting,
    Transferring,
    /// Everything has arrived and is being stored.
    Finishing,
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedText {
    pub id: String,
    pub peer_name: String,
    pub text: String,
    pub received_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    /// Shown for another device to scan.
    pub invitation: Option<Invitation>,
    /// The latest attempt, until it is dismissed with `pair_cancel`.
    pub attempt: Option<PairingAttempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    pub uri: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAttempt {
    pub peer_name: String,
    /// To compare with the other device.
    pub code: Option<String>,
    pub status: PairingStatus,
    pub error: Option<ApiError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingStatus {
    Connecting,
    /// Waits for `pair_confirm` here.
    Comparing,
    /// Waits for the other device.
    Waiting,
    Paired,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{code:?}: {detail}")]
pub struct ApiError {
    pub code: ErrorCode,
    /// English, for logs and bug reports.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    NotFound,
    /// Only reported by clients: there is no engine to ask.
    NotRunning,
    /// The state on disk was written by a newer version.
    NewerData,
    AlreadyRunning,
    /// The system does not let the app use the local network.
    NotPermitted,
    DiscoveryFailed,
    /// Not nearby, asleep, or behind a firewall.
    Unreachable,
    ConnectionLost,
    TimedOut,
    /// Another device answered in its place.
    IdentityMismatch,
    /// The two devices run versions that do not understand each other.
    VersionMismatch,
    Declined,
    Busy,
    Blocked,
    /// Stopped on the other device.
    CancelledByPeer,
    /// On the receiving device, like the next two.
    InsufficientSpace,
    FileTooLarge,
    StorageFailed,
    /// A file was edited, moved or deleted while it was sent.
    SourceChanged,
    SourceUnreadable,
    NothingToSend,
    TextTooLong,
    /// The invitation or code was not accepted in time, or was used before.
    PairingExpired,
    Internal,
}

impl ApiError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }

    pub(crate) fn not_found(what: &str) -> Self {
        Self::new(ErrorCode::NotFound, format!("no such {what}"))
    }

    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, detail)
    }
}

impl From<&TransportError> for ApiError {
    fn from(err: &TransportError) -> Self {
        use ErrorCode as Code;
        let code = match err {
            TransportError::Unreachable(_) => Code::Unreachable,
            TransportError::IdentityMismatch => Code::IdentityMismatch,
            TransportError::ConnectionLost(_) => Code::ConnectionLost,
            TransportError::Stalled(_) => Code::TimedOut,
            TransportError::Declined { code, .. } => match *code {
                verdict_code::INSUFFICIENT_SPACE => Code::InsufficientSpace,
                verdict_code::FILE_TOO_LARGE => Code::FileTooLarge,
                verdict_code::BUSY | verdict_code::RATE_LIMITED => Code::Busy,
                verdict_code::BLOCKED => Code::Blocked,
                _ => Code::Declined,
            },
            TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, .. } => Code::CancelledByPeer,
            TransportError::Cancelled { .. } => Code::ConnectionLost,
            TransportError::Remote { code, .. } => match *code {
                error_code::UNSUPPORTED_VERSION | error_code::UNKNOWN_CRITICAL_FRAME => Code::VersionMismatch,
                error_code::SOURCE_CHANGED => Code::SourceChanged,
                error_code::SOURCE_UNREADABLE => Code::SourceUnreadable,
                error_code::SESSION_TIMEOUT => Code::TimedOut,
                error_code::STORAGE_FAILED => Code::StorageFailed,
                _ => Code::Internal,
            },
            TransportError::SourceChanged(_) => Code::SourceChanged,
            TransportError::SourceUnreadable { .. } => Code::SourceUnreadable,
            TransportError::NothingToSend => Code::NothingToSend,
            TransportError::TextTooLong => Code::TextTooLong,
            TransportError::Storage(StorageError::InsufficientSpace { .. }) => Code::InsufficientSpace,
            TransportError::Storage(StorageError::FileTooLarge) => Code::FileTooLarge,
            TransportError::Storage(StorageError::Io(_)) | TransportError::Io(_) => Code::StorageFailed,
            TransportError::Storage(_) | TransportError::Identity(_) | TransportError::Protocol(_) => Code::Internal,
        };
        Self::new(code, err.to_string())
    }
}

impl From<TransportError> for ApiError {
    fn from(err: TransportError) -> Self {
        Self::from(&err)
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        Self::new(ErrorCode::StorageFailed, err.to_string())
    }
}

impl From<Problem> for ApiError {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::NotPermitted => Self::new(ErrorCode::NotPermitted, "the system denied local network access"),
            Problem::Failed(detail) => Self::new(ErrorCode::DiscoveryFailed, detail),
        }
    }
}

impl From<nearlane_identity::IdentityError> for ApiError {
    fn from(err: nearlane_identity::IdentityError) -> Self {
        Self::new(ErrorCode::Internal, err.to_string())
    }
}
