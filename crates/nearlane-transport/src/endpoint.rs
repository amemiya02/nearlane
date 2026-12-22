//! The device's single QUIC socket, used both to listen and to dial.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use nearlane_identity::{DeviceKey, IdentityError, TrustPolicy, build_client_tls_config, build_server_tls_config};
use nearlane_proto::{ALPN_PAIR, ALPN_TRANSFER};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, ConnectionError, MtuDiscoveryConfig, ServerConfig, TransportConfig};
use socket2::{Domain, Protocol, Socket, Type};

use crate::{Result, TransportError, is_local};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// A peer that stops answering keepalives is gone after this long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const KEEP_ALIVE: Duration = Duration::from_secs(10);
/// Data streams a peer may have open at once. Each can hold one 4 MiB unit in memory.
const MAX_DATA_STREAMS: u32 = 16;

#[derive(Clone)]
pub struct Endpoint {
    inner: quinn::Endpoint,
}

impl Endpoint {
    /// Listen on `addr`, or on any free port if that one is taken.
    ///
    /// Any well-formed device key may connect; the caller decides what each key is allowed to do.
    pub fn bind(addr: SocketAddr, key: &DeviceKey, name: &str) -> Result<Self> {
        let alpns = vec![ALPN_TRANSFER.to_vec(), ALPN_PAIR.to_vec()];
        let tls = build_server_tls_config(key, name, TrustPolicy::AcceptAnyP256, alpns)?;
        let crypto = QuicServerConfig::try_from(tls).map_err(|e| IdentityError::Cert(e.to_string()))?;
        let mut server = ServerConfig::with_crypto(Arc::new(crypto));
        server.transport_config(transport_config());

        let socket = match udp_socket(addr) {
            Err(_) if addr.port() != 0 => udp_socket(SocketAddr::new(addr.ip(), 0))?,
            result => result?,
        };
        let inner = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            Some(server),
            socket,
            Arc::new(quinn::TokioRuntime),
        )?;
        Ok(Self { inner })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.inner.local_addr()?)
    }

    /// The next connection attempt, or `None` once the endpoint is closed.
    pub async fn accept(&self) -> Option<quinn::Incoming> {
        self.inner.accept().await
    }

    /// Connect to `addr` as `key`, requiring the peer to satisfy `policy`. This is the only place
    /// that opens connections, so nothing ever leaves the local network.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        key: &DeviceKey,
        name: &str,
        policy: TrustPolicy,
        alpn: &[u8],
    ) -> Result<quinn::Connection> {
        if !is_local(addr.ip()) {
            return Err(TransportError::Unreachable(format!("{addr} is not on the local network")));
        }
        let tls = build_client_tls_config(key, name, policy, vec![alpn.to_vec()])?;
        let crypto = QuicClientConfig::try_from(tls).map_err(|e| IdentityError::Cert(e.to_string()))?;
        let mut client = ClientConfig::new(Arc::new(crypto));
        client.transport_config(transport_config());
        #[expect(clippy::disallowed_methods, reason = "checked above")]
        let connecting = self.inner.connect_with(client, addr, "nearlane.local");
        let connecting = connecting.map_err(|e| TransportError::Unreachable(e.to_string()))?;
        match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Ok(Ok(connection)) => Ok(connection),
            // TLS alerts occupy 0x100..=0x1ff. Raised locally, they mean our pin check failed.
            Ok(Err(ConnectionError::TransportError(e))) if (0x100..0x200).contains(&u64::from(e.code)) => {
                Err(TransportError::IdentityMismatch)
            }
            Ok(Err(e)) => Err(TransportError::Unreachable(e.to_string())),
            Err(_) => Err(TransportError::Unreachable("timed out".into())),
        }
    }

    /// Tell every connected peer we are leaving, then stop.
    pub async fn shutdown(&self) {
        self.inner.close(0u32.into(), b"shutdown");
        let _ = tokio::time::timeout(Duration::from_secs(1), self.inner.wait_idle()).await;
    }
}

fn transport_config() -> Arc<TransportConfig> {
    const MIB: u32 = 1024 * 1024;
    let mut config = TransportConfig::default();
    config
        .max_concurrent_bidi_streams(4u32.into())
        .max_concurrent_uni_streams(MAX_DATA_STREAMS.into())
        .stream_receive_window((8 * MIB).into())
        .receive_window((32 * MIB).into())
        // Bytes sent but not yet acknowledged. Small enough that a finished write means the data
        // is really on its way, which is what stall detection relies on.
        .send_window(u64::from(8 * MIB))
        .max_idle_timeout(Some(IDLE_TIMEOUT.try_into().expect("fits a QUIC varint")))
        .keep_alive_interval(Some(KEEP_ALIVE));
    // Start at the size every path must carry; discovery finds jumbo frames on wired links.
    let mut mtu = MtuDiscoveryConfig::default();
    mtu.upper_bound(9000);
    config.mtu_discovery_config(Some(mtu));
    Arc::new(config)
}

fn udp_socket(addr: SocketAddr) -> Result<std::net::UdpSocket> {
    /// The OS default (under 1 MiB) drops packets in bursts at multi-gigabit speeds.
    const BUFFER: usize = 4 * 1024 * 1024;
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    // Best effort: some systems cap these lower.
    let _ = socket.set_recv_buffer_size(BUFFER);
    let _ = socket.set_send_buffer_size(BUFFER);
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    Ok(socket.into())
}
