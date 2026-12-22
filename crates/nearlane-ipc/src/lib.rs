//! How apps on this computer talk to the background service, and the words they use.
//!
//! One JSON request per line, one JSON reply per line, over a Unix socket or a named pipe that
//! only the same user can use. See [`nearlane_core::Request`] and [`nearlane_core::Snapshot`].

mod client;
mod describe;
mod endpoint;
mod server;
mod words;

pub use client::Client;
pub use describe::format_bytes;
pub use endpoint::default_endpoint;
pub use server::Server;
pub use words::Words;

/// Longer than any sensible request, short enough not to exhaust memory.
const MAX_REQUEST_BYTES: u64 = 16 << 20;

#[cfg(unix)]
fn user_id() -> u32 {
    // SAFETY: has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// In a folder that everybody can write to, somebody else may have been first.
#[cfg(unix)]
fn is_same_user(peer: &tokio::net::UnixStream) -> bool {
    peer.peer_cred().is_ok_and(|peer| peer.uid() == user_id())
}
