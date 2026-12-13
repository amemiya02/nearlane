//! Isolated Manual-Only Update Checker (`nearlane-updater`) (§1.1 #1, §8.1 #4, §10.4).
//!
//! - The ONLY crate in Nearlane allowed to contact a configured release endpoint.
//! - Triggered strictly on explicit user action ("Check for Updates"); NEVER periodic in v1.
//! - Mandatory cryptographic signature verification (ECDSA P-256 release signing key) over the
//!   manifest AND BLAKE3 digest verification over downloaded update artifacts.
//! - Store builds (iOS, Android, Flathub) and distro packages never invoke this module.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nearlane_identity::{IdentitySigner, verify_ecdsa_sha256};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("disallowed update URL '{0}': only configured host is allowed")]
    DisallowedHost(String),
    #[error("signature verification failed: release manifest is untrusted")]
    UntrustedSignature,
    #[error("artifact digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("HTTP/network error: {0}")]
    Network(String),
    #[error("invalid manifest JSON: {0}")]
    Manifest(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub platform: String,
    pub arch: String,
    pub download_url: String,
    pub blake3_hex: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub published_at: String,
    pub notes_en: String,
    pub notes_zh_hans: String,
    pub artifacts: Vec<ReleaseArtifact>,
}

/// Signed envelope published at the configured update endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedReleaseEnvelope {
    /// Canonical JSON bytes of `ReleaseManifest` (base64 encoded so signature binds exact bytes).
    pub manifest_b64: String,
    /// ECDSA P-256 SHA-256 ASN.1 DER signature by Nearlane offline release key (base64).
    pub signature_b64: String,
}

impl SignedReleaseEnvelope {
    pub fn sign(
        manifest: &ReleaseManifest,
        release_key: &dyn IdentitySigner,
    ) -> Result<Self, UpdaterError> {
        let raw = serde_json::to_vec(manifest)?;
        let sig = release_key
            .sign_ecdsa_sha256(&raw)
            .map_err(|_| UpdaterError::UntrustedSignature)?;
        Ok(Self {
            manifest_b64: STANDARD.encode(&raw),
            signature_b64: STANDARD.encode(&sig),
        })
    }

    pub fn verify_and_decode(
        &self,
        pinned_release_spki_der: &[u8],
    ) -> Result<ReleaseManifest, UpdaterError> {
        let raw = STANDARD
            .decode(&self.manifest_b64)
            .map_err(|_| UpdaterError::UntrustedSignature)?;
        let sig = STANDARD
            .decode(&self.signature_b64)
            .map_err(|_| UpdaterError::UntrustedSignature)?;
        verify_ecdsa_sha256(pinned_release_spki_der, &raw, &sig)
            .map_err(|_| UpdaterError::UntrustedSignature)?;
        Ok(serde_json::from_slice(&raw)?)
    }
}

/// Verify downloaded installer/archive bytes against the signed manifest's BLAKE3 digest (§10.4).
pub fn verify_artifact_bytes(artifact: &ReleaseArtifact, data: &[u8]) -> Result<(), UpdaterError> {
    let actual = hex::encode(blake3::hash(data).as_bytes());
    if actual.eq_ignore_ascii_case(&artifact.blake3_hex) {
        Ok(())
    } else {
        Err(UpdaterError::DigestMismatch {
            expected: artifact.blake3_hex.clone(),
            actual,
        })
    }
}

/// Configuration pinning the exact allowed update host and release public key.
#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    pub allowed_host: String,
    pub port: u16,
    pub manifest_path: String,
    pub pinned_release_spki_der: Vec<u8>,
}

/// Manually fetch and verify the signed release manifest ONLY from `cfg.allowed_host` (§10.4).
///
/// Designed for explicit user click ("Check for Updates") and standalone mock-server verification (§8.1 #4).
pub async fn check_for_updates_manual(
    cfg: &UpdaterConfig,
    target_host: &str,
) -> Result<ReleaseManifest, UpdaterError> {
    if target_host != cfg.allowed_host {
        return Err(UpdaterError::DisallowedHost(target_host.to_string()));
    }
    let addr = format!("{}:{}", cfg.allowed_host, cfg.port);
    let mut stream = TcpStream::connect(&addr)
        .await
        .map_err(|e| UpdaterError::Network(e.to_string()))?;

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Nearlane-Updater/1\r\nConnection: close\r\n\r\n",
        cfg.manifest_path, cfg.allowed_host
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| UpdaterError::Network(e.to_string()))?;

    let mut resp = Vec::new();
    stream
        .take(512 * 1024)
        .read_to_end(&mut resp)
        .await
        .map_err(|e| UpdaterError::Network(e.to_string()))?;

    let body_start = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .ok_or_else(|| UpdaterError::Network("malformed HTTP response".into()))?;
    let envelope: SignedReleaseEnvelope = serde_json::from_slice(&resp[body_start..])?;
    envelope.verify_and_decode(&cfg.pinned_release_spki_der)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nearlane_identity::{KeyStorageKind, SoftwareIdentityKey};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn verifies_signed_manifest_and_rejects_tampering_or_wrong_host() {
        let release_key = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let payload = b"fake-nearlane-dmg-bytes";
        let manifest = ReleaseManifest {
            version: "0.2.0".into(),
            published_at: "2026-12-13T00:00:00Z".into(),
            notes_en: "Security and throughput improvements".into(),
            notes_zh_hans: "安全性与吞吐量优化".into(),
            artifacts: vec![ReleaseArtifact {
                platform: "macos".into(),
                arch: "arm64".into(),
                download_url: "https://updates.nearlane.app/nearlane-0.2.0.dmg".into(),
                blake3_hex: hex::encode(blake3::hash(payload).as_bytes()),
                size_bytes: payload.len() as u64,
            }],
        };

        let envelope = SignedReleaseEnvelope::sign(&manifest, &release_key).unwrap();
        let body = serde_json::to_string(&envelope).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(http.as_bytes()).await;
            }
        });

        let cfg = UpdaterConfig {
            allowed_host: "127.0.0.1".into(),
            port,
            manifest_path: "/release.json".into(),
            pinned_release_spki_der: release_key.spki_der().to_vec(),
        };

        // Wrong host rejected immediately before any socket connect
        assert!(matches!(
            check_for_updates_manual(&cfg, "evil.example.com").await,
            Err(UpdaterError::DisallowedHost(_))
        ));

        // Configured host succeeds and signature verifies
        let fetched = check_for_updates_manual(&cfg, "127.0.0.1").await.unwrap();
        assert_eq!(fetched.version, "0.2.0");
        assert!(verify_artifact_bytes(&fetched.artifacts[0], payload).is_ok());
        assert!(verify_artifact_bytes(&fetched.artifacts[0], b"tampered").is_err());

        // Tampered manifest fails signature check
        let mut bad_env = envelope;
        bad_env.manifest_b64 = STANDARD.encode(b"{}");
        assert!(matches!(
            bad_env.verify_and_decode(release_key.spki_der()),
            Err(UpdaterError::UntrustedSignature)
        ));
    }
}
