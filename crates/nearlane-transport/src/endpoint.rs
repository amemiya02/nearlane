//! QUIC endpoint configuration with TLS 1.3 mTLS, pluggable Cubic/BBR congestion control,
//! explicit NIC binding (`IP_BOUND_IF` / `SO_BINDTODEVICE`), and 9000B wired MTU discovery (§5.3).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use nearlane_identity::{
    EXPORTER_LABEL_PATH_BIND, EXPORTER_LABEL_SAS, IdentitySigner, SpkiHash, TrustPolicy,
    build_client_tls_config, build_server_tls_config, derive_sas_code, extract_spki_from_cert,
};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, Endpoint, EndpointConfig, MtuDiscoveryConfig, ServerConfig, TransportConfig};
use rustls_pki_types::CertificateDer;
use socket2::{Domain, Protocol, Socket, Type};

use crate::TransportError;

/// Pluggable congestion control algorithm (§5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CongestionAlgorithm {
    #[default]
    Cubic,
    Bbr,
}

/// Transport tuning parameters for a QUIC endpoint.
#[derive(Debug, Clone)]
pub struct EndpointTuning {
    pub congestion: CongestionAlgorithm,
    /// Enable 20-second idle keepalive for desktop Fleet links (disabled on mobile §5.3).
    pub enable_keepalive: bool,
    /// Upper MTU discovery bound (9000 for jumbo wired links §5.3).
    pub mtu_upper_bound: u16,
    /// Optional OS interface index (`IP_BOUND_IF`) or name (`SO_BINDTODEVICE`) to pin socket.
    pub bind_interface_index: Option<u32>,
    pub bind_interface_name: Option<String>,
}

impl Default for EndpointTuning {
    fn default() -> Self {
        Self {
            congestion: CongestionAlgorithm::Cubic,
            enable_keepalive: true,
            mtu_upper_bound: 9000,
            bind_interface_index: None,
            bind_interface_name: None,
        }
    }
}

/// Build `quinn::TransportConfig` according to §5.3.
pub fn build_transport_config(tuning: &EndpointTuning) -> Arc<TransportConfig> {
    let mut cfg = TransportConfig::default();
    cfg.max_concurrent_bidi_streams(64u32.into());
    cfg.max_concurrent_uni_streams(512u32.into());
    // Large stream & connection receive windows to saturate 2.5G / 10G LAN links
    cfg.stream_receive_window((16 * 1024 * 1024u32).into());
    cfg.receive_window((64 * 1024 * 1024u32).into());
    cfg.send_window(64 * 1024 * 1024);

    if tuning.enable_keepalive {
        // Desktop links send 10s keepalives and detect dead peers within 30s
        cfg.max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()));
        cfg.keep_alive_interval(Some(Duration::from_secs(10)));
    } else {
        // Mobile links omit idle keepalive (§5.3); keep 75s idle ceiling so 60s Guest approval can complete
        cfg.max_idle_timeout(Some(Duration::from_secs(75).try_into().unwrap()));
    }

    let mut mtu = MtuDiscoveryConfig::default();
    mtu.upper_bound(tuning.mtu_upper_bound.max(1200));
    cfg.mtu_discovery_config(Some(mtu));

    match tuning.congestion {
        CongestionAlgorithm::Cubic => {
            cfg.congestion_controller_factory(Arc::new(quinn::congestion::CubicConfig::default()));
        }
        CongestionAlgorithm::Bbr => {
            cfg.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
        }
    }

    Arc::new(cfg)
}

/// Create a UDP socket optionally bound to a specific OS network interface (§5.3 NIC binding).
pub fn bind_udp_socket(
    bind_addr: SocketAddr,
    tuning: &EndpointTuning,
) -> Result<std::net::UdpSocket, TransportError> {
    let domain = match bind_addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };
    let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    // Generous kernel UDP buffers for high-speed LAN links
    let _ = sock.set_send_buffer_size(8 * 1024 * 1024);
    let _ = sock.set_recv_buffer_size(8 * 1024 * 1024);

    #[cfg(target_os = "macos")]
    if let Some(if_idx) = tuning.bind_interface_index {
        use std::os::unix::io::AsRawFd;
        let idx = if_idx as libc::c_uint;
        unsafe {
            match bind_addr {
                SocketAddr::V4(_) => {
                    libc::setsockopt(
                        sock.as_raw_fd(),
                        libc::IPPROTO_IP,
                        libc::IP_BOUND_IF,
                        &idx as *const _ as *const libc::c_void,
                        std::mem::size_of::<libc::c_uint>() as libc::socklen_t,
                    );
                }
                SocketAddr::V6(_) => {
                    libc::setsockopt(
                        sock.as_raw_fd(),
                        libc::IPPROTO_IPV6,
                        libc::IPV6_BOUND_IF,
                        &idx as *const _ as *const libc::c_void,
                        std::mem::size_of::<libc::c_uint>() as libc::socklen_t,
                    );
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    if let Some(ref if_name) = tuning.bind_interface_name {
        let _ = sock.bind_device(Some(if_name.as_bytes()));
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = tuning;

    sock.bind(&bind_addr.into())?;
    sock.set_nonblocking(true)?;
    Ok(sock.into())
}

/// Create a listening QUIC server endpoint (tries requested port, falls back to ephemeral port 0 if busy per §3.1).
pub fn create_server_endpoint(
    bind_addr: SocketAddr,
    signer: Arc<dyn IdentitySigner>,
    device_name: &str,
    client_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
    tuning: &EndpointTuning,
) -> Result<Endpoint, TransportError> {
    let rustls_server = build_server_tls_config(signer, device_name, client_policy, alpns)?;
    let quic_server = QuicServerConfig::try_from(rustls_server)
        .map_err(|e| TransportError::Identity(nearlane_identity::IdentityError::Cert(e.to_string())))?;
    let mut server_cfg = ServerConfig::with_crypto(Arc::new(quic_server));
    server_cfg.transport_config(build_transport_config(tuning));

    let udp = match bind_udp_socket(bind_addr, tuning) {
        Ok(s) => s,
        Err(_) if bind_addr.port() != 0 => {
            // §3.1: Fall back to random port if default port 53318 is occupied
            let fallback = SocketAddr::new(bind_addr.ip(), 0);
            bind_udp_socket(fallback, tuning)?
        }
        Err(e) => return Err(e),
    };

    let endpoint = Endpoint::new(
        EndpointConfig::default(),
        Some(server_cfg),
        udp,
        Arc::new(quinn::TokioRuntime),
    )?;
    Ok(endpoint)
}

/// Create a QUIC client endpoint ready to dial peers with specified trust policy & ALPNs.
pub fn create_client_endpoint(
    bind_addr: Option<SocketAddr>,
    signer: Arc<dyn IdentitySigner>,
    device_name: &str,
    server_policy: TrustPolicy,
    alpns: Vec<Vec<u8>>,
    tuning: &EndpointTuning,
) -> Result<Endpoint, TransportError> {
    let rustls_client = build_client_tls_config(signer, device_name, server_policy, alpns)?;
    let quic_client = QuicClientConfig::try_from(rustls_client)
        .map_err(|e| TransportError::Identity(nearlane_identity::IdentityError::Cert(e.to_string())))?;
    let mut client_cfg = ClientConfig::new(Arc::new(quic_client));
    client_cfg.transport_config(build_transport_config(tuning));

    let addr = bind_addr.unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
    let udp = bind_udp_socket(addr, tuning)?;
    let mut endpoint = Endpoint::new(
        EndpointConfig::default(),
        None,
        udp,
        Arc::new(quinn::TokioRuntime),
    )?;
    endpoint.set_default_client_config(client_cfg);
    Ok(endpoint)
}

/// Extract verified peer `(spki_der, SpkiHash)` from an established QUIC mTLS connection.
pub fn peer_spki_from_connection(conn: &quinn::Connection) -> Result<(Vec<u8>, SpkiHash), TransportError> {
    let identity = conn
        .peer_identity()
        .ok_or_else(|| TransportError::PathBindingFailed("missing peer certificate".into()))?;
    let certs = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| TransportError::PathBindingFailed("unexpected peer identity type".into()))?;
    let leaf = certs
        .first()
        .ok_or_else(|| TransportError::PathBindingFailed("empty peer cert chain".into()))?;
    extract_spki_from_cert(leaf)
        .map_err(|e| TransportError::PathBindingFailed(format!("invalid peer cert: {e}")))
}

/// Derive 32 bytes of TLS 1.3 exported keying material for multi-path binding (§5.3).
pub fn export_path_binding_key(conn: &quinn::Connection) -> Result<[u8; 32], TransportError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL_PATH_BIND, b"nearlane/1")
        .map_err(|_| TransportError::TlsExporter)?;
    Ok(out)
}

/// Derive the 6-digit SAS verification code from a live QUIC TLS 1.3 connection (§5.1).
pub fn export_sas_code(conn: &quinn::Connection) -> Result<String, TransportError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL_SAS, b"nearlane")
        .map_err(|_| TransportError::TlsExporter)?;
    Ok(derive_sas_code(&out))
}
