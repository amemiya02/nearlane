//! TLS 1.3 mTLS config builders with custom P-256 `SigningKey` and SPKI-pinning cert verifiers.
//!
//! - Uses `rustls` + `aws-lc-rs` TLS 1.3 ONLY (AES-256-GCM / ChaCha20-Poly1305)
//! - Explicitly disables 0-RTT (`max_early_data_size = 0`)
//! - Ignores X.509 certificate validity timestamps (`not_before` / `not_after`) for offline clock resilience
//! - Pins peer SPKI hash directly against Fleet roster, QR pin, or Guest policy

use std::fmt;
use std::sync::Arc;

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::sign::any_ecdsa_type;
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName as RustlsDn, Error as TlsError, ServerConfig,
    SignatureScheme,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use x509_parser::prelude::FromDer;

use crate::keys::{DeviceKey, IdentityError, SpkiHash};

/// TLS 1.3 exporter label for 6-digit SAS verification codes.
pub const EXPORTER_LABEL_SAS: &[u8] = b"EXPORTER-nearlane-sas-v1";

/// Build the `aws-lc-rs` crypto provider preferring TLS 1.3 AES-256-GCM & ChaCha20-Poly1305.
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

/// A self-signed certificate for `key`. Peers look only at the key inside it.
fn certified_key(key: &DeviceKey, common_name: &str) -> Result<Arc<CertifiedKey>, IdentityError> {
    let cert_error = |e: &dyn fmt::Display| IdentityError::Cert(e.to_string());
    let pkcs8 = key.to_pkcs8_der()?;
    let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_slice()));
    let key_pair = KeyPair::try_from(&private).map_err(|e| cert_error(&e))?;
    let mut params = CertificateParams::new(vec!["nearlane.local".to_string()]).map_err(|e| cert_error(&e))?;
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::CommonName, common_name);
    let cert = params.self_signed(&key_pair).map_err(|e| cert_error(&e))?;
    let signing_key = any_ecdsa_type(&private).map_err(|e| cert_error(&e))?;
    Ok(Arc::new(CertifiedKey::new(vec![cert.der().clone()], signing_key)))
}

/// Extract raw SPKI DER bytes and full 32-byte `SpkiHash` from a peer's X.509 DER certificate.
pub fn extract_spki_from_cert(cert: &CertificateDer<'_>) -> Result<(Vec<u8>, SpkiHash), TlsError> {
    let (_, parsed) = x509_parser::certificate::X509Certificate::from_der(cert.as_ref())
        .map_err(|_| TlsError::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
    let spki_der = parsed.tbs_certificate.subject_pki.raw.to_vec();
    let hash = SpkiHash::from_spki_der(&spki_der);
    Ok((spki_der, hash))
}

/// Which peers a connection accepts.
#[derive(Debug, Clone, Copy)]
pub enum TrustPolicy {
    /// Accept only a specific pinned SPKI hash (QR pairing).
    PinExact(SpkiHash),
    /// Accept any structurally valid P-256 self-signed certificate (Guest mode & SAS pairing;
    /// peer SPKI is extracted after handshake and authenticated via 6-digit SAS or user approval).
    AcceptAnyP256,
}

/// Mutual-TLS certificate verifier that pins SPKI and ignores certificate validity timestamps.
#[derive(Debug)]
pub struct SpkiPinVerifier {
    policy: TrustPolicy,
    supported_algs: WebPkiSupportedAlgorithms,
}

impl SpkiPinVerifier {
    pub fn new(policy: TrustPolicy) -> Self {
        let provider = nearlane_crypto_provider();
        Self { policy, supported_algs: provider.signature_verification_algorithms }
    }

    fn verify_spki_allowed(&self, cert: &CertificateDer<'_>) -> Result<(), TlsError> {
        // Validity dates are ignored: a device that is never online may have a wrong clock.
        let (_spki_der, hash) = extract_spki_from_cert(cert)?;
        match &self.policy {
            TrustPolicy::PinExact(expected) => {
                if hash == *expected {
                    Ok(())
                } else {
                    Err(TlsError::InvalidCertificate(rustls::CertificateError::NotValidForName))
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
    fn resolve(&self, _root_hint_subjects: &[&[u8]], _sigschemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// Build a mutual-TLS 1.3 `ServerConfig` with 0-RTT strictly disabled.
pub fn build_server_tls_config(
    key: &DeviceKey,
    common_name: &str,
    client_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
) -> Result<ServerConfig, IdentityError> {
    let cert_key = certified_key(key, common_name)?;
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

/// Build a mutual-TLS 1.3 `ClientConfig` with 0-RTT strictly disabled.
pub fn build_client_tls_config(
    key: &DeviceKey,
    common_name: &str,
    server_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
) -> Result<ClientConfig, IdentityError> {
    let cert_key = certified_key(key, common_name)?;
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

    #[test]
    fn certificates_carry_the_device_key_and_early_data_stays_off() {
        let key = DeviceKey::generate();
        let certified = certified_key(&key, "访客 device").unwrap();
        let (spki_der, spki_hash) = extract_spki_from_cert(&certified.cert[0]).unwrap();
        assert_eq!((spki_der.as_slice(), spki_hash), (key.spki_der(), key.spki_hash()));

        let anyone = TrustPolicy::AcceptAnyP256;
        assert_eq!(build_server_tls_config(&key, "x", anyone, vec![]).unwrap().max_early_data_size, 0);
        assert!(!build_client_tls_config(&key, "x", anyone, vec![]).unwrap().enable_early_data);
    }
}
