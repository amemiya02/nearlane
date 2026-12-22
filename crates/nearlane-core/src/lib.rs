//! Everything Nearlane does, behind one small interface: [`Engine::call`] takes a [`Request`], and
//! [`Snapshot`] is all there is to show.
//!
//! - `outbox` delivers transfers, waiting for the user's own devices to come back if needed.
//! - `inbox` answers incoming connections and asks the user about strangers.
//! - `pairing` makes two devices trust each other, `devices` finds them and keeps them in sync.

mod api;
mod devices;
mod engine;
mod inbox;
mod log;
mod outbox;
mod pairing;
mod store;

pub use api::*;
pub use engine::{Engine, EngineConfig};
pub use nearlane_discovery::Visibility;
pub use nearlane_transport::LocalAddress;
