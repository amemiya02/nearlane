//! QR SPKI Pinning + 128-bit One-Time Token & 6-digit SAS Pairing Session.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use rand::rngs::OsRng;

use crate::keys::{IdentityError, SpkiHash};

/// Pairing window lifetime: 120 seconds.
pub const PAIRING_TTL: Duration = Duration::from_secs(120);
/// Maximum failed pairing attempts before automatic closure.
pub const PAIRING_MAX_FAILURES: u32 = 3;

/// Parsed QR pairing payload (`nearlane://pair?v=1&spki=...&token=...&addrs=...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrPairingPayload {
    pub version: u16,
    pub spki_hash: SpkiHash,
    pub one_time_token: [u8; 16],
    pub addr_hints: Vec<SocketAddr>,
}

impl QrPairingPayload {
    pub fn encode_uri(&self) -> String {
        let spki_b64 = URL_SAFE_NO_PAD.encode(self.spki_hash.0);
        let tok_b64 = URL_SAFE_NO_PAD.encode(self.one_time_token);
        let addrs: Vec<String> = self.addr_hints.iter().map(|a| a.to_string()).collect();
        format!("nearlane://pair?v={}&spki={}&token={}&addrs={}", self.version, spki_b64, tok_b64, addrs.join(","))
    }

    pub fn parse_uri(uri: &str) -> Result<Self, IdentityError> {
        let rest = uri
            .strip_prefix("nearlane://pair?")
            .ok_or_else(|| IdentityError::Pairing("invalid pairing URI scheme".into()))?;
        let mut version = None;
        let mut spki = None;
        let mut token = None;
        let mut addrs = Vec::new();

        for part in rest.split('&') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            match k {
                "v" => {
                    version = Some(v.parse::<u16>().map_err(|_| IdentityError::Pairing("invalid version".into()))?);
                }
                "spki" => {
                    let bytes =
                        URL_SAFE_NO_PAD.decode(v).map_err(|_| IdentityError::Pairing("invalid spki base64".into()))?;
                    if bytes.len() != 32 {
                        return Err(IdentityError::Pairing("spki hash must be 32 bytes".into()));
                    }
                    let mut arr = [0u8; 32];
                    arr.copy_from_slice(&bytes);
                    spki = Some(SpkiHash(arr));
                }
                "token" => {
                    let bytes =
                        URL_SAFE_NO_PAD.decode(v).map_err(|_| IdentityError::Pairing("invalid token base64".into()))?;
                    if bytes.len() != 16 {
                        return Err(IdentityError::Pairing("token must be 16 bytes".into()));
                    }
                    let mut arr = [0u8; 16];
                    arr.copy_from_slice(&bytes);
                    token = Some(arr);
                }
                "addrs" if !v.is_empty() => {
                    for a in v.split(',') {
                        if let Ok(sock) = a.parse::<SocketAddr>() {
                            addrs.push(sock);
                        }
                    }
                }
                _ => {}
            }
        }

        let version = version.ok_or_else(|| IdentityError::Pairing("missing v".into()))?;
        if version != 1 {
            return Err(IdentityError::Pairing(format!("unsupported pairing version {version}")));
        }
        Ok(Self {
            version,
            spki_hash: spki.ok_or_else(|| IdentityError::Pairing("missing spki".into()))?,
            one_time_token: token.ok_or_else(|| IdentityError::Pairing("missing token".into()))?,
            addr_hints: addrs,
        })
    }
}

/// Active pairing acceptance window on the listening side (120s TTL, max 3 failures).
#[derive(Debug, Clone)]
pub struct PairingWindow {
    pub payload: QrPairingPayload,
    pub created_at: Instant,
    pub ttl: Duration,
    pub failures: u32,
    pub closed: bool,
}

impl PairingWindow {
    pub fn open(local_spki_hash: SpkiHash, addr_hints: Vec<SocketAddr>) -> Self {
        let mut token = [0u8; 16];
        OsRng.fill_bytes(&mut token);
        Self {
            payload: QrPairingPayload { version: 1, spki_hash: local_spki_hash, one_time_token: token, addr_hints },
            created_at: Instant::now(),
            ttl: PAIRING_TTL,
            failures: 0,
            closed: false,
        }
    }

    pub fn is_open(&self) -> bool {
        !self.closed && self.failures < PAIRING_MAX_FAILURES && self.created_at.elapsed() < self.ttl
    }

    /// Constant-time verification of the 128-bit one-time pairing token.
    pub fn verify_token(&mut self, presented: &[u8; 16]) -> Result<(), IdentityError> {
        if !self.is_open() {
            return Err(IdentityError::Pairing("pairing window is closed or expired".into()));
        }
        let mut diff = 0u8;
        for (a, b) in self.payload.one_time_token.iter().zip(presented.iter()) {
            diff |= a ^ b;
        }
        if diff == 0 {
            self.closed = true; // one-time use
            Ok(())
        } else {
            self.failures += 1;
            if self.failures >= PAIRING_MAX_FAILURES {
                self.closed = true;
            }
            Err(IdentityError::Pairing("invalid pairing token".into()))
        }
    }
}

/// What a device sends before it knows the other's number, so that it cannot pick its own to fit.
pub fn sas_commitment(number: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key("nearlane 2026 verification code commitment v1", number)
}

/// The six digits that people compare. They depend on the encrypted connection, so they differ if
/// somebody sits in between, and on a number from each side. The one who connected committed to
/// its number before seeing the other: with only a million codes, somebody in between could
/// otherwise try keys until both sides show the same one.
pub fn derive_sas_code(tls_exporter_32: &[u8; 32], from_initiator: &[u8; 32], from_responder: &[u8; 32]) -> String {
    let numbers = [b"nearlane-sas-6digit-v2".as_slice(), from_initiator, from_responder].concat();
    let hash = blake3::keyed_hash(tls_exporter_32, &numbers);
    let raw = u32::from_be_bytes([hash.as_bytes()[0], hash.as_bytes()[1], hash.as_bytes()[2], hash.as_bytes()[3]]);
    format!("{:06}", raw % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_payload_roundtrip_and_lockout() {
        let spki = SpkiHash([0xAB; 32]);
        let mut win = PairingWindow::open(spki, vec!["192.168.1.10:53318".parse().unwrap()]);
        let uri = win.payload.encode_uri();
        let parsed = QrPairingPayload::parse_uri(&uri).unwrap();
        assert_eq!(parsed, win.payload);

        // 3 bad attempts lock out the window
        assert!(win.verify_token(&[0u8; 16]).is_err());
        assert!(win.is_open());
        assert!(win.verify_token(&[1u8; 16]).is_err());
        assert!(win.is_open());
        assert!(win.verify_token(&[2u8; 16]).is_err());
        assert!(!win.is_open());

        // Even the real token is now rejected
        let real = win.payload.one_time_token;
        assert!(win.verify_token(&real).is_err());
    }

    #[test]
    fn verification_codes_have_six_digits_and_depend_on_everything() {
        let mut codes = std::collections::HashSet::new();
        for seed in 1..=100 {
            for (secret, ours, theirs) in [(seed, 0, 0), (0, seed, 0), (0, 0, seed)] {
                let code = derive_sas_code(&[secret; 32], &[ours; 32], &[theirs; 32]);
                assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()), "{code}");
                codes.insert(code);
            }
        }
        assert!(codes.len() > 295, "{}", codes.len());
    }
}
