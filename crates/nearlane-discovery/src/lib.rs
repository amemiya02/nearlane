//! Nearlane Multi-Level Discovery (L1 DNS-SD/mDNS, L2 Network-Fingerprinted Unicast Probe, L3 BLE Beacon).
//!
//! Conforms to `docs/architecture-v1.1.md` §5.2:
//! - Three visibility modes: Everyone, FleetOnly (rotating 8-byte HMAC, no device name), Stealth
//! - Interface selection excluding VPN/VM by default (configurable override), prioritizing scoped IPv6 link-local
//! - L2 unicast probe cache strictly gated on matching `NetworkFingerprint` (silent on unknown networks)

pub mod interfaces;
pub mod mdns;
pub mod unicast;

pub use interfaces::*;
pub use mdns::*;
pub use unicast::*;

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use nearlane_identity::{FleetRoster, SpkiHash};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("DNS wire encoding/decoding error: {0}")]
    Dns(String),
}

/// Visibility mode controlling what is advertised on local networks (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisibilityMode {
    /// Broadcasts device name + ephemeral Guest ID.
    Everyone,
    /// Broadcasts NO device name; only rotating 8-byte HMAC derived from Fleet presence key.
    FleetOnly,
    /// Does not broadcast; initiate-only.
    Stealth,
}

/// A discovered peer on the local network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    /// Unique instance key from DNS-SD or Fleet SPKI.
    pub instance_id: String,
    /// Display name (None if discovered purely via Fleet-only tag before handshake).
    pub device_name: Option<String>,
    /// Whether this peer matched our Fleet presence key tag or known Fleet unicast cache.
    pub is_fleet_hint: bool,
    /// Known Fleet SPKI hash if resolved via L2 cache or previous session.
    pub known_spki_hash: Option<SpkiHash>,
    /// Guest ephemeral ID hex (present in `Everyone` mode).
    pub guest_id_hex: Option<String>,
    /// Candidate socket addresses sorted by preference (wired / scoped IPv6 link-local first).
    pub addresses: Vec<SocketAddr>,
    /// Last seen unix timestamp in milliseconds.
    pub last_seen_ms: i64,
}

/// Discovery configuration shared across L1/L2/L3 backends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConfig {
    pub visibility: VisibilityMode,
    pub device_name: String,
    pub quic_port: u16,
    pub allow_vpn: bool,
    pub allow_vm: bool,
    /// Phase 4 L3 BLE beacon (default false per D7).
    pub enable_ble_beacon: bool,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            visibility: VisibilityMode::Everyone,
            device_name: "Nearlane Device".into(),
            quic_port: nearlane_proto::DEFAULT_QUIC_PORT,
            allow_vpn: false,
            allow_vm: false,
            enable_ble_beacon: false,
        }
    }
}

/// Generate the L3 16-byte rotating BLE beacon payload (Phase 4, default off).
pub fn current_ble_beacon(roster: &FleetRoster) -> [u8; 16] {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    FleetRoster::compute_ble_beacon(&roster.presence_keys.current.key, now_secs / 900)
}

/// Check whether an observed 16-byte BLE beacon belongs to our Fleet.
pub fn matches_ble_beacon(roster: &FleetRoster, beacon: &[u8; 16]) -> bool {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let slice = now_secs / 900;
    let slices = [slice.saturating_sub(1), slice, slice.saturating_add(1)];
    let keys: Vec<&[u8; 32]> = std::iter::once(&roster.presence_keys.current.key)
        .chain(roster.presence_keys.previous.iter().map(|p| &p.key))
        .collect();
    for k in keys {
        for s in slices {
            if FleetRoster::compute_ble_beacon(k, s) == *beacon {
                return true;
            }
        }
    }
    false
}
