//! Nearlane Identity, ECDSA P-256 Keystore, TLS 1.3 SPKI Pinning, Pairing & Fleet Roster.
//!
//! Conforms to `docs/architecture-v1.1.md` §5.1 (D1, D5, D6):
//! - ECDSA P-256 long-term device identity key (hardware-backed where available, with explicit fallback)
//! - `DeviceId` = BLAKE3(SPKI)[..16] (display/index only); trust ALWAYS verifies full 32-byte `SpkiHash`
//! - Self-signed X.509 certificates; verifiers pin SPKI and ignore certificate validity windows
//! - TLS 1.3 mTLS via `aws-lc-rs`, 0-RTT strictly disabled
//! - Pairing via QR SPKI pinning + 128-bit one-time token, or 6-digit TLS exporter SAS
//! - Signed Fleet roster with revocation tombstones and rotating 32-byte Fleet presence key
//! - Independent 24-hour ephemeral in-memory P-256 Guest identity

pub mod fleet;
pub mod keys;
pub mod pairing;
pub mod tls;

pub use fleet::*;
pub use keys::*;
pub use pairing::*;
pub use tls::*;
