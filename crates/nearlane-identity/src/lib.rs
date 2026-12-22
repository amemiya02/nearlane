//! Who a device is, and which devices belong together.
//!
//! A device is its P-256 key. Trust always compares the full 32-byte hash of that key; the shorter
//! [`DeviceId`] is only for display. Certificates merely carry the key, so their names and dates
//! are ignored.

mod fleet;
mod keys;
mod pairing;
mod tls;

pub use fleet::*;
pub use keys::*;
pub use pairing::*;
pub use tls::*;
