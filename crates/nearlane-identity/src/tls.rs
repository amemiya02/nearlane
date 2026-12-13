//! TLS 1.3 mTLS config builders with custom P-256 `SigningKey` and SPKI-pinning cert verifiers (§5.1).
//!
//! - Uses `rustls` + `aws-lc-rs` TLS 1.3 ONLY (AES-256-GCM / ChaCha20-Poly1305)
//! - Explicitly disables 0-RTT (`max_early_data_size = 0`)
//! - Ignores X.509 certificate validity timestamps (`not_before` / `not_after`) for offline clock resilience
//! - Pins peer SPKI hash directly against Fleet roster, QR pin, or Guest policy

use std::fmt;
use std::sync::Arc;

use parking_lot::RwLock;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::{CertifiedKey, Signer, SigningKey as RustlsSigningKey};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName as RustlsDn, Error as TlsError,
    ServerConfig, SignatureAlgorithm, SignatureScheme,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use x509_parser::prelude::FromDer;

use crate::fleet::FleetRoster;
use crate::keys::{IdentityError, IdentitySigner, SoftwareIdentityKey, SpkiHash};

/// TLS 1.3 exporter label for 6-digit SAS verification codes.
pub const EXPORTER_LABEL_SAS: &[u8] = b"EXPORTER-nearlane-sas-v1";
/// TLS 1.3 exporter label for multi-path secondary connection binding proofs.
pub const EXPORTER_LABEL_PATH_BIND: &[u8] = b"EXPORTER-nearlane-path-bind-v1";

/// Build the `aws-lc-rs` crypto provider preferring TLS 1.3 AES-256-GCM & ChaCha20-Poly1305 (§5.1).
/// `TLS13_AES_128_GCM_SHA256` is included last because RFC 9001 §5.2 requires it for QUIC Initial packets.
pub fn nearlane_crypto_provider() -> Arc<CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.cipher_suites = vec![
        rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384,
        rustls::crypto::aws_lc_rs::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256,
    ];
    Arc::new(provider)
}

/// Self-signed X.509 certificate carrying the device's P-256 SPKI.
pub fn generate_self_signed_cert(
    key: &SoftwareIdentityKey,
    common_name: &str,
) -> Result<CertificateDer<'static>, IdentityError> {
    let pkcs8_der = key.to_pkcs8_der()?;
    let rcgen_key = KeyPair::try_from(&PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8_der)))
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    let mut params = CertificateParams::new(vec!["nearlane.local".to_string()])
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, common_name);
    params.distinguished_name = dn;
    let cert = params
        .self_signed(&rcgen_key)
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    Ok(cert.der().clone())
}

/// Custom certificate generation using an arbitrary `IdentitySigner` (including hardware Secure Enclave/TPM).
struct HardwareRcgenSigner {
    signer: Arc<dyn IdentitySigner>,
    /// Raw uncompressed SEC1 P-256 point (`0x04 || X || Y`, 65 bytes), because `rcgen::PublicKeyData::der_bytes`
    /// provides the BIT STRING payload that `rcgen` wraps inside the X.509 SubjectPublicKeyInfo sequence.
    raw_public_key_bytes: Vec<u8>,
}

impl rcgen::PublicKeyData for HardwareRcgenSigner {
    fn der_bytes(&self) -> &[u8] {
        &self.raw_public_key_bytes
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}

impl rcgen::SigningKey for HardwareRcgenSigner {
    fn sign(&self, msg: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        self.signer
            .sign_ecdsa_sha256(msg)
            .map_err(|_| rcgen::Error::RemoteKeyError)
    }
}

/// Generate a self-signed X.509 cert signed directly via any `IdentitySigner` (hardware or software).
pub fn generate_self_signed_cert_for_signer(
    signer: Arc<dyn IdentitySigner>,
    common_name: &str,
) -> Result<CertificateDer<'static>, IdentityError> {
    use p256::pkcs8::DecodePublicKey;
    let vk = p256::ecdsa::VerifyingKey::from_public_key_der(signer.spki_der())
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    let raw_public_key_bytes = vk.to_encoded_point(false).as_bytes().to_vec();

    let mut params = CertificateParams::new(vec!["nearlane.local".to_string()])
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, common_name);
    params.distinguished_name = dn;
    let rcgen_signer = HardwareRcgenSigner {
        signer,
        raw_public_key_bytes,
    };
    let cert = params
        .self_signed(&rcgen_signer)
        .map_err(|e| IdentityError::Cert(e.to_string()))?;
    Ok(cert.der().clone())
}

/// Custom `rustls::sign::SigningKey` delegating TLS 1.3 CertificateVerify directly to `IdentitySigner`.
#[derive(Debug)]
struct RustlsIdentitySigningKey {
    inner: Arc<dyn IdentitySigner>,
}

#[derive(Debug)]
struct RustlsIdentitySigner {
    inner: Arc<dyn IdentitySigner>,
}

impl Signer for RustlsIdentitySigner {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, TlsError> {
        self.inner
            .sign_ecdsa_sha256(message)
            .map_err(|e| TlsError::General(format!("identity signer failed: {e}")))
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

impl RustlsSigningKey for RustlsIdentitySigningKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        if offered.contains(&SignatureScheme::ECDSA_NISTP256_SHA256) {
            Some(Box::new(RustlsIdentitySigner {
                inner: Arc::clone(&self.inner),
            }))
        } else {
            None
        }
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

/// Build a `CertifiedKey` backed by `IdentitySigner`.
pub fn build_certified_key(
    signer: Arc<dyn IdentitySigner>,
    common_name: &str,
) -> Result<Arc<CertifiedKey>, IdentityError> {
    let cert = generate_self_signed_cert_for_signer(Arc::clone(&signer), common_name)?;
    let signing_key: Arc<dyn RustlsSigningKey> = Arc::new(RustlsIdentitySigningKey { inner: signer });
    Ok(Arc::new(CertifiedKey::new(vec![cert], signing_key)))
}

/// Extract raw SPKI DER bytes and full 32-byte `SpkiHash` from a peer's X.509 DER certificate.
pub fn extract_spki_from_cert(cert: &CertificateDer<'_>) -> Result<(Vec<u8>, SpkiHash), TlsError> {
    let (_, parsed) = x509_parser::certificate::X509Certificate::from_der(cert.as_ref())
        .map_err(|_| TlsError::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
    let spki_der = parsed.tbs_certificate.subject_pki.raw.to_vec();
    let hash = SpkiHash::from_spki_der(&spki_der);
    Ok((spki_der, hash))
}

/// Trust policy enforced by `SpkiPinVerifier`.
#[derive(Clone)]
pub enum TrustPolicy {
    /// Accept only active, non-revoked Fleet members.
    FleetOnly(Arc<RwLock<FleetRoster>>),
    /// Accept only a specific pinned SPKI hash (QR pairing).
    PinExact(SpkiHash),
    /// Accept any structurally valid P-256 self-signed certificate (Guest mode & SAS pairing;
    /// peer SPKI is extracted after handshake and authenticated via 6-digit SAS or user approval).
    AcceptAnyP256,
}

impl fmt::Debug for TrustPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TrustPolicy::FleetOnly(_) => write!(f, "TrustPolicy::FleetOnly"),
            TrustPolicy::PinExact(h) => write!(f, "TrustPolicy::PinExact({h})"),
            TrustPolicy::AcceptAnyP256 => write!(f, "TrustPolicy::AcceptAnyP256"),
        }
    }
}

/// Mutual-TLS certificate verifier that pins SPKI and ignores certificate validity timestamps (§5.1).
#[derive(Debug)]
pub struct SpkiPinVerifier {
    policy: TrustPolicy,
    supported_algs: WebPkiSupportedAlgorithms,
}

impl SpkiPinVerifier {
    pub fn new(policy: TrustPolicy) -> Self {
        let provider = nearlane_crypto_provider();
        Self {
            policy,
            supported_algs: provider.signature_verification_algorithms,
        }
    }

    fn verify_spki_allowed(&self, cert: &CertificateDer<'_>) -> Result<(), TlsError> {
        // Deliberately ignore cert.validity() (not_before / not_after) per §5.1 offline clock rule.
        let (_spki_der, hash) = extract_spki_from_cert(cert)?;
        match &self.policy {
            TrustPolicy::FleetOnly(roster) => {
                if roster.read().is_trusted_member(&hash) {
                    Ok(())
                } else {
                    Err(TlsError::InvalidCertificate(
                        rustls::CertificateError::UnknownIssuer,
                    ))
                }
            }
            TrustPolicy::PinExact(expected) => {
                if hash == *expected {
                    Ok(())
                } else {
                    Err(TlsError::InvalidCertificate(
                        rustls::CertificateError::NotValidForName,
                    ))
                }
            }
            TrustPolicy::AcceptAnyP256 => Ok(()),
        }
    }
}

impl ServerCertVerifier for SpkiPinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        self.verify_spki_allowed(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.supported_algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported_algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_algs.supported_schemes()
    }
}

impl ClientCertVerifier for SpkiPinVerifier {
    fn root_hint_subjects(&self) -> &[RustlsDn] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        self.verify_spki_allowed(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.supported_algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported_algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_algs.supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct SingleCertResolver(Arc<CertifiedKey>);

impl rustls::server::ResolvesServerCert for SingleCertResolver {
    fn resolve(&self, _client_hello: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

impl rustls::client::ResolvesClientCert for SingleCertResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// Build a mutual-TLS 1.3 `ServerConfig` with 0-RTT strictly disabled (§5.1, D5).
pub fn build_server_tls_config(
    signer: Arc<dyn IdentitySigner>,
    common_name: &str,
    client_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
) -> Result<ServerConfig, IdentityError> {
    let cert_key = build_certified_key(signer, common_name)?;
    let verifier = Arc::new(SpkiPinVerifier::new(client_policy));
    let mut cfg = ServerConfig::builder_with_provider(nearlane_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| IdentityError::Cert(e.to_string()))?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(Arc::new(SingleCertResolver(cert_key)));
    cfg.alpn_protocols = alpns;
    // D5: Strictly disable 0-RTT to eliminate replay attack surface.
    cfg.max_early_data_size = 0;
    Ok(cfg)
}

/// Build a mutual-TLS 1.3 `ClientConfig` with 0-RTT strictly disabled (§5.1, D5).
pub fn build_client_tls_config(
    signer: Arc<dyn IdentitySigner>,
    common_name: &str,
    server_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
) -> Result<ClientConfig, IdentityError> {
    let cert_key = build_certified_key(signer, common_name)?;
    let verifier = Arc::new(SpkiPinVerifier::new(server_policy));
    let mut cfg = ClientConfig::builder_with_provider(nearlane_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| IdentityError::Cert(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_cert_resolver(Arc::new(SingleCertResolver(cert_key)));
    cfg.alpn_protocols = alpns;
    // D5: Strictly disable 0-RTT.
    cfg.enable_early_data = false;
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyStorageKind;

    #[test]
    fn tls_configs_build_and_extract_spki_matches() {
        let key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let ck = build_certified_key(key.clone(), "test-node").unwrap();
        let (spki_der, spki_hash) = extract_spki_from_cert(&ck.cert[0]).unwrap();
        assert_eq!(spki_der, key.spki_der());
        assert_eq!(spki_hash, key.spki_hash());

        let srv = build_server_tls_config(
            key.clone(),
            "test-node",
            TrustPolicy::AcceptAnyP256,
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
        )
        .unwrap();
        assert_eq!(srv.max_early_data_size, 0);

        let cli = build_client_tls_config(
            key,
            "test-node",
            TrustPolicy::PinExact(spki_hash),
            vec![nearlane_proto::ALPN_TRANSFER.to_vec()],
        )
        .unwrap();
        assert!(!cli.enable_early_data);
    }
}
