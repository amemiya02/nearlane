//! Device keys, and the hashes that identify them.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use p256::ecdsa::signature::{Signer as _, Verifier as _};
use p256::ecdsa::{DerSignature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use parking_lot::Mutex;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

/// First 16 bytes of `BLAKE3(spki_der)` — index and display only, NEVER used alone for trust decisions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 16]);

/// Full 32-byte `BLAKE3(spki_der)` — authoritative trust identifier.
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

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("key encoding error: {0}")]
    Encoding(String),
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("certificate error: {0}")]
    Cert(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("pairing error: {0}")]
    Pairing(String),
    #[error("device list error: {0}")]
    Roster(String),
}

/// An ECDSA P-256 key pair that identifies a device.
pub struct DeviceKey {
    signing_key: SigningKey,
    spki_der: Vec<u8>,
    spki_hash: SpkiHash,
}

impl fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceKey({})", self.spki_hash.device_id())
    }
}

impl DeviceKey {
    /// A fresh key that exists only in memory.
    pub fn generate() -> Self {
        Self::from_signing_key(SigningKey::random(&mut OsRng))
    }

    fn from_signing_key(signing_key: SigningKey) -> Self {
        let public = signing_key.verifying_key().to_public_key_der();
        let spki_der = public.expect("a P-256 public key always encodes").into_vec();
        let spki_hash = SpkiHash::from_spki_der(&spki_der);
        Self { signing_key, spki_der, spki_hash }
    }

    /// Load the key stored at `path`, creating it on first use. Only this user can read the file.
    pub fn load_or_create(path: &Path) -> Result<Self, IdentityError> {
        match fs::read(path) {
            Ok(der) => {
                let key = SigningKey::from_pkcs8_der(&Zeroizing::new(der));
                return Ok(Self::from_signing_key(key.map_err(|e| IdentityError::Encoding(e.to_string()))?));
            }
            // Any other failure must not silently replace the device's identity.
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            Err(_) => {}
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let key = Self::generate();
        let tmp = path.with_extension("key.tmp");
        let _ = fs::remove_file(&tmp);
        let mut file = create_private(&tmp)?;
        file.write_all(&key.to_pkcs8_der()?)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(key)
    }

    pub(crate) fn to_pkcs8_der(&self) -> Result<Zeroizing<Vec<u8>>, IdentityError> {
        let der = self.signing_key.to_pkcs8_der().map_err(|e| IdentityError::Encoding(e.to_string()))?;
        Ok(Zeroizing::new(der.as_bytes().to_vec()))
    }

    /// The public key, as SubjectPublicKeyInfo DER.
    pub fn spki_der(&self) -> &[u8] {
        &self.spki_der
    }

    pub fn spki_hash(&self) -> SpkiHash {
        self.spki_hash
    }

    pub fn device_id(&self) -> DeviceId {
        self.spki_hash.device_id()
    }

    /// Sign with ECDSA over SHA-256, as ASN.1 DER.
    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        let signature: DerSignature = self.signing_key.sign(message);
        signature.as_bytes().to_vec()
    }
}

/// Create a file nobody else can read, at any point in its existence.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Verify an ASN.1 DER signature made by [`DeviceKey::sign`].
pub fn verify_signature(spki_der: &[u8], message: &[u8], signature: &[u8]) -> Result<(), IdentityError> {
    let key = VerifyingKey::from_public_key_der(spki_der).map_err(|e| IdentityError::Encoding(e.to_string()))?;
    let signature = DerSignature::try_from(signature).map_err(|_| IdentityError::InvalidSignature)?;
    key.verify(message, &signature).map_err(|_| IdentityError::InvalidSignature)
}

/// The key shown to strangers. It changes daily and is unrelated to the device's real identity, so
/// sending to someone does not let them recognize this device later.
pub struct GuestKey {
    current: Mutex<(Arc<DeviceKey>, Instant)>,
}

impl GuestKey {
    const LIFETIME: Duration = Duration::from_secs(24 * 3600);

    pub fn current(&self) -> Arc<DeviceKey> {
        let mut current = self.current.lock();
        if current.1.elapsed() >= Self::LIFETIME {
            *current = (Arc::new(DeviceKey::generate()), Instant::now());
        }
        Arc::clone(&current.0)
    }
}

impl Default for GuestKey {
    fn default() -> Self {
        Self { current: Mutex::new((Arc::new(DeviceKey::generate()), Instant::now())) }
    }
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_key_is_private_stable_and_never_replaced_by_accident() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("sub/identity.key");
        let created = DeviceKey::load_or_create(&path).unwrap().spki_hash();
        assert_eq!(DeviceKey::load_or_create(&path).unwrap().spki_hash(), created);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::write(&path, b"damaged").unwrap();
        assert!(DeviceKey::load_or_create(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
    }

    #[test]
    fn signatures_bind_the_key_and_the_message() {
        let (key, other) = (DeviceKey::generate(), DeviceKey::generate());
        let signature = key.sign(b"message");
        verify_signature(key.spki_der(), b"message", &signature).unwrap();
        assert!(verify_signature(key.spki_der(), b"massage", &signature).is_err());
        assert!(verify_signature(other.spki_der(), b"message", &signature).is_err());
    }
}
