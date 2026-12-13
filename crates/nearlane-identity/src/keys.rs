//! ECDSA P-256 device identity keys, SPKI hashing, persistent 0600 storage, and 24h Guest ephemeral keys.

use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use p256::ecdsa::signature::{Signer as _, Verifier as _};
use p256::ecdsa::{DerSignature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use parking_lot::RwLock;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// First 16 bytes of `BLAKE3(spki_der)` — index and display only, NEVER used alone for trust decisions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 16]);

/// Full 32-byte `BLAKE3(spki_der)` — authoritative trust identifier (§5.1).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpkiHash(pub [u8; 32]);

impl Serialize for DeviceId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for DeviceId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

impl Serialize for SpkiHash {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for SpkiHash {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

impl DeviceId {
    pub fn from_spki_hash(hash: &SpkiHash) -> Self {
        let mut id = [0u8; 16];
        id.copy_from_slice(&hash.0[..16]);
        Self(id)
    }

    pub fn short_display(&self) -> String {
        hex::encode(&self.0[..4])
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, IdentityError> {
        let bytes = hex::decode(s).map_err(|e| IdentityError::Encoding(e.to_string()))?;
        if bytes.len() != 16 {
            return Err(IdentityError::Encoding("DeviceId must be 16 bytes".into()));
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({})", self.to_hex())
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl SpkiHash {
    pub fn from_spki_der(spki_der: &[u8]) -> Self {
        Self(*blake3::hash(spki_der).as_bytes())
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId::from_spki_hash(self)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, IdentityError> {
        let bytes = hex::decode(s).map_err(|e| IdentityError::Encoding(e.to_string()))?;
        if bytes.len() != 32 {
            return Err(IdentityError::Encoding("SpkiHash must be 32 bytes".into()));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for SpkiHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SpkiHash({})", self.to_hex())
    }
}

impl fmt::Display for SpkiHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Where the private key is stored; surfaced in UI when hardware keystore is unavailable (§5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyStorageKind {
    HardwareSecureEnclave,
    HardwareTpm,
    HardwareStrongBox,
    KeychainSoftware,
    SecretService,
    File0600,
    EphemeralMemory,
}

impl KeyStorageKind {
    pub fn is_hardware_backed(self) -> bool {
        matches!(
            self,
            Self::HardwareSecureEnclave | Self::HardwareTpm | Self::HardwareStrongBox
        )
    }
}

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("key encoding error: {0}")]
    Encoding(String),
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("certificate error: {0}")]
    Cert(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("pairing error: {0}")]
    Pairing(String),
    #[error("fleet roster error: {0}")]
    Roster(String),
}

/// Abstract ECDSA P-256 signing interface allowing Secure Enclave / TPM / Keystore / software backends.
pub trait IdentitySigner: Send + Sync + fmt::Debug {
    /// SubjectPublicKeyInfo DER bytes of the ECDSA P-256 public key.
    fn spki_der(&self) -> &[u8];
    /// Full 32-byte BLAKE3 hash of SPKI DER.
    fn spki_hash(&self) -> SpkiHash;
    /// Storage backing kind (hardware vs software fallback).
    fn storage_kind(&self) -> KeyStorageKind;
    /// Sign message with ECDSA P-256 + SHA-256, returning ASN.1 DER signature bytes.
    fn sign_ecdsa_sha256(&self, msg: &[u8]) -> Result<Vec<u8>, IdentityError>;
}

/// Software-backed ECDSA P-256 identity key (also used for ephemeral Guest keys and file-0600 fallback).
pub struct SoftwareIdentityKey {
    signing_key: SigningKey,
    spki_der: Vec<u8>,
    spki_hash: SpkiHash,
    storage_kind: KeyStorageKind,
}

impl fmt::Debug for SoftwareIdentityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftwareIdentityKey")
            .field("device_id", &self.spki_hash.device_id())
            .field("storage_kind", &self.storage_kind)
            .finish()
    }
}

impl SoftwareIdentityKey {
    pub fn generate(storage_kind: KeyStorageKind) -> Self {
        let signing_key = SigningKey::random(&mut OsRng);
        Self::from_signing_key(signing_key, storage_kind)
    }

    pub fn from_signing_key(signing_key: SigningKey, storage_kind: KeyStorageKind) -> Self {
        let verifying_key = *signing_key.verifying_key();
        let spki_der = verifying_key
            .to_public_key_der()
            .expect("P-256 SPKI DER encoding never fails")
            .as_bytes()
            .to_vec();
        let spki_hash = SpkiHash::from_spki_der(&spki_der);
        Self {
            signing_key,
            spki_der,
            spki_hash,
            storage_kind,
        }
    }

    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>, IdentityError> {
        let doc = self
            .signing_key
            .to_pkcs8_der()
            .map_err(|e| IdentityError::Encoding(e.to_string()))?;
        Ok(doc.as_bytes().to_vec())
    }

    pub fn from_pkcs8_der(der: &[u8], storage_kind: KeyStorageKind) -> Result<Self, IdentityError> {
        let signing_key = SigningKey::from_pkcs8_der(der)
            .map_err(|e| IdentityError::Encoding(e.to_string()))?;
        Ok(Self::from_signing_key(signing_key, storage_kind))
    }

    /// Load or create a persistent key file with strict `0600` permissions on Unix (§5.1 fallback).
    pub fn load_or_create_file(path: &Path) -> Result<Self, IdentityError> {
        if path.exists() {
            let bytes = fs::read(path)?;
            return Self::from_pkcs8_der(&bytes, KeyStorageKind::File0600);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let key = Self::generate(KeyStorageKind::File0600);
        let der = key.to_pkcs8_der()?;
        let tmp = path.with_extension("key.tmp");
        fs::write(&tmp, &der)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, path)?;
        Ok(key)
    }

    pub fn device_id(&self) -> DeviceId {
        self.spki_hash.device_id()
    }

    pub fn spki_der(&self) -> &[u8] {
        &self.spki_der
    }

    pub fn spki_hash(&self) -> SpkiHash {
        self.spki_hash
    }
}

impl IdentitySigner for SoftwareIdentityKey {
    fn spki_der(&self) -> &[u8] {
        &self.spki_der
    }

    fn spki_hash(&self) -> SpkiHash {
        self.spki_hash
    }

    fn storage_kind(&self) -> KeyStorageKind {
        self.storage_kind
    }

    fn sign_ecdsa_sha256(&self, msg: &[u8]) -> Result<Vec<u8>, IdentityError> {
        let sig: DerSignature = self.signing_key.sign(msg);
        Ok(sig.as_bytes().to_vec())
    }
}

/// Verify an ECDSA P-256 + SHA-256 ASN.1 DER signature against an SPKI DER public key.
pub fn verify_ecdsa_sha256(spki_der: &[u8], msg: &[u8], sig_der: &[u8]) -> Result<(), IdentityError> {
    let vk = VerifyingKey::from_public_key_der(spki_der)
        .map_err(|e| IdentityError::Encoding(e.to_string()))?;
    let sig = DerSignature::try_from(sig_der).map_err(|_| IdentityError::InvalidSignature)?;
    vk.verify(msg, &sig)
        .map_err(|_| IdentityError::InvalidSignature)
}

/// Two-tier operational key wrapper for platforms where hardware root signing P95 > 50 ms (§5.1 S4).
#[derive(Debug)]
pub struct TwoTierIdentityKey {
    pub root: Arc<dyn IdentitySigner>,
    pub operational: SoftwareIdentityKey,
    /// Root signature over `"nearlane-opkey-v1" || operational.spki_der || issued_at_ms`.
    pub delegation_sig: Vec<u8>,
    pub issued_at_ms: i64,
}

impl TwoTierIdentityKey {
    pub fn issue(root: Arc<dyn IdentitySigner>) -> Result<Self, IdentityError> {
        let operational = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let issued_at_ms = now_unix_ms();
        let mut msg = Vec::with_capacity(32 + operational.spki_der().len());
        msg.extend_from_slice(b"nearlane-opkey-v1");
        msg.extend_from_slice(operational.spki_der());
        msg.extend_from_slice(&issued_at_ms.to_le_bytes());
        let delegation_sig = root.sign_ecdsa_sha256(&msg)?;
        Ok(Self {
            root,
            operational,
            delegation_sig,
            issued_at_ms,
        })
    }

    pub fn verify_delegation(&self) -> Result<(), IdentityError> {
        let mut msg = Vec::with_capacity(32 + self.operational.spki_der().len());
        msg.extend_from_slice(b"nearlane-opkey-v1");
        msg.extend_from_slice(self.operational.spki_der());
        msg.extend_from_slice(&self.issued_at_ms.to_le_bytes());
        verify_ecdsa_sha256(self.root.spki_der(), &msg, &self.delegation_sig)
    }
}

/// Ephemeral Guest identity manager: independent P-256 key rotated every 24 hours in memory (§5.1).
pub struct GuestIdentityManager {
    inner: RwLock<(Arc<SoftwareIdentityKey>, Instant)>,
    rotation_interval: Duration,
}

impl GuestIdentityManager {
    pub fn new() -> Self {
        Self::with_rotation_interval(Duration::from_secs(24 * 3600))
    }

    pub fn with_rotation_interval(rotation_interval: Duration) -> Self {
        let key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        Self {
            inner: RwLock::new((key, Instant::now())),
            rotation_interval,
        }
    }

    pub fn current(&self) -> Arc<SoftwareIdentityKey> {
        {
            let guard = self.inner.read();
            if guard.1.elapsed() < self.rotation_interval {
                return Arc::clone(&guard.0);
            }
        }
        let mut guard = self.inner.write();
        if guard.1.elapsed() >= self.rotation_interval {
            guard.0 = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
            guard.1 = Instant::now();
        }
        Arc::clone(&guard.0)
    }

    pub fn force_rotate(&self) -> Arc<SoftwareIdentityKey> {
        let mut guard = self.inner.write();
        guard.0 = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        guard.1 = Instant::now();
        Arc::clone(&guard.0)
    }
}

impl Default for GuestIdentityManager {
    fn default() -> Self {
        Self::new()
    }
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
