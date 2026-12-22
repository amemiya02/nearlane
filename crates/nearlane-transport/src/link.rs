//! A connection to one peer and its ordered control channel.

use std::net::SocketAddr;
use std::time::Duration;

use nearlane_identity::{EXPORTER_LABEL_SAS, SpkiHash, derive_sas_code, extract_spki_from_cert, sas_commitment};
use nearlane_proto::{
    ErrorFrame, Hello, MAX_CONTROL_FRAME_BYTES, MIN_SUPPORTED_PROTO_MAJOR, PROTO_MAJOR, PROTO_MINOR, SessionOffer,
    WireFrame, caps, error_code, read_envelope,
};
use rustls_pki_types::CertificateDer;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

use crate::{Result, TransportError, unexpected};

const HELLO_TIMEOUT: Duration = Duration::from_secs(8);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// Frames are read and written by their own tasks. Dropping a pending [`recv`](Self::recv) or
/// abandoning a transfer halfway therefore never leaves half a frame on the wire.
pub struct PeerLink {
    connection: quinn::Connection,
    peer: SpkiHash,
    peer_name: String,
    initiator: bool,
    /// Our number for the verification code, and what the peer sent for it. See [`Hello::sas`].
    our_number: [u8; 32],
    their_sas: [u8; 32],
    outgoing: Option<mpsc::UnboundedSender<Vec<u8>>>,
    incoming: Mutex<mpsc::Receiver<Result<WireFrame>>>,
    writer: Option<JoinHandle<()>>,
}

impl PeerLink {
    /// Greet the peer on a connection we opened.
    pub async fn initiate(connection: quinn::Connection, local_name: &str) -> Result<Self> {
        let number = rand::random();
        let greet = async {
            let (mut send, mut recv) = connection.open_bi().await?;
            let link_id = rand::random();
            send.write_all(&hello(link_id, local_name, sas_commitment(&number)).encode()?).await?;
            match read_frame(&mut recv).await? {
                Some(WireFrame::Hello(h)) if h.link_id == link_id => Ok((send, recv, h)),
                Some(WireFrame::Hello(_)) => Err(TransportError::Protocol("greeting mismatch".into())),
                Some(other) => Err(unexpected(other)),
                None => Err(TransportError::ConnectionLost("closed during greeting".into())),
            }
        };
        let (send, recv, hello) = within_hello_timeout(greet).await?;
        check_version(&hello)?;
        Self::start(connection, send, recv, hello, true, number)
    }

    /// Answer the peer's greeting on a connection it opened.
    pub async fn accept(connection: quinn::Connection, local_name: &str) -> Result<Self> {
        let number = rand::random();
        let greet = async {
            let (mut send, mut recv) = connection.accept_bi().await?;
            match read_frame(&mut recv).await? {
                Some(WireFrame::Hello(h)) => {
                    if let Err(err) = check_version(&h) {
                        let detail = err.to_string();
                        let code = error_code::UNSUPPORTED_VERSION;
                        let frame = WireFrame::Error(ErrorFrame { code, transfer_id: None, detail });
                        send.write_all(&frame.encode()?).await?;
                        let _ = send.finish();
                        let _ = send.stopped().await;
                        return Err(err);
                    }
                    send.write_all(&self::hello(h.link_id, local_name, number).encode()?).await?;
                    Ok((send, recv, h))
                }
                Some(other) => Err(unexpected(other)),
                None => Err(TransportError::ConnectionLost("closed during greeting".into())),
            }
        };
        let (send, recv, hello) = within_hello_timeout(greet).await?;
        Self::start(connection, send, recv, hello, false, number)
    }

    fn start(
        connection: quinn::Connection,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
        hello: Hello,
        initiator: bool,
        our_number: [u8; 32],
    ) -> Result<Self> {
        let peer = peer_key(&connection)?.1;
        let (outgoing, mut to_write) = mpsc::unbounded_channel::<Vec<u8>>();
        let writer = tokio::spawn(async move {
            while let Some(frame) = to_write.recv().await {
                if send.write_all(&frame).await.is_err() {
                    return;
                }
            }
            if send.finish().is_ok() {
                let _ = send.stopped().await;
            }
        });
        let (read, incoming) = mpsc::channel(64);
        tokio::spawn(async move {
            loop {
                let frame = match read_frame(&mut recv).await {
                    Ok(Some(WireFrame::UnknownNonCritical { .. })) => continue,
                    Ok(Some(frame)) => Ok(frame),
                    Ok(None) => return,
                    Err(err) => Err(err),
                };
                let failed = frame.is_err();
                if read.send(frame).await.is_err() || failed {
                    return;
                }
            }
        });
        Ok(Self {
            connection,
            peer,
            peer_name: hello.device_name,
            initiator,
            our_number,
            their_sas: hello.sas,
            outgoing: Some(outgoing),
            incoming: Mutex::new(incoming),
            writer: Some(writer),
        })
    }

    pub fn peer(&self) -> SpkiHash {
        self.peer
    }

    pub fn peer_name(&self) -> &str {
        &self.peer_name
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    /// Whether the peer runs version 0.1.4 or older.
    pub fn peer_is_old(&self) -> bool {
        self.their_sas == [0; 32]
    }

    /// Six digits both people can compare to rule out a machine in the middle. Whoever accepted
    /// the connection needs the offer for it. There is none with a peer up to version 0.1.4, whose
    /// codes somebody in between could make match.
    pub fn sas_code(&self, offer: Option<&SessionOffer>) -> Result<Option<String>> {
        if self.peer_is_old() {
            return Ok(None);
        }
        if self.initiator {
            return sas_code(&self.connection, &self.our_number, &self.their_sas).map(Some);
        }
        let revealed = offer.map(|offer| offer.sas_reveal).unwrap_or_default();
        if sas_commitment(&revealed) != self.their_sas {
            return Err(TransportError::Protocol("the verification code was tampered with".into()));
        }
        sas_code(&self.connection, &revealed, &self.our_number).map(Some)
    }

    /// Offer a transfer, which completes what the peer needs for the verification code.
    pub fn send_offer(&self, offer: SessionOffer) -> Result<()> {
        self.send(&WireFrame::SessionOffer(SessionOffer { sas_reveal: self.our_number, ..offer }))
    }

    /// Queue a control frame. Frames arrive in the order they were queued.
    pub fn send(&self, frame: &WireFrame) -> Result<()> {
        self.control_sender().send(frame)
    }

    /// The next control frame. Safe to use in `select!`.
    pub async fn recv(&self) -> Result<WireFrame> {
        match self.incoming.lock().await.recv().await {
            Some(result) => result,
            None => Err(TransportError::ConnectionLost("closed by the other device".into())),
        }
    }

    pub(crate) fn control_sender(&self) -> ControlSender {
        ControlSender(self.outgoing.clone().expect("only taken by close()"))
    }

    pub(crate) fn connection(&self) -> &quinn::Connection {
        &self.connection
    }

    pub fn is_closed(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    /// Resolves once the connection has ended, for whatever reason.
    pub async fn closed(&self) {
        self.connection.closed().await;
    }

    /// Deliver every queued frame, then close. Dropping the link instead closes at once.
    pub async fn close(mut self) {
        self.outgoing = None;
        if let Some(writer) = self.writer.take() {
            let _ = tokio::time::timeout(FLUSH_TIMEOUT, writer).await;
        }
    }
}

impl Drop for PeerLink {
    fn drop(&mut self) {
        self.connection.close(0u32.into(), b"done");
    }
}

#[derive(Clone)]
pub(crate) struct ControlSender(mpsc::UnboundedSender<Vec<u8>>);

impl ControlSender {
    pub(crate) fn send(&self, frame: &WireFrame) -> Result<()> {
        self.0.send(frame.encode()?).map_err(|_| TransportError::ConnectionLost("control channel closed".into()))
    }
}

fn hello(link_id: [u8; 16], device_name: &str, sas: [u8; 32]) -> WireFrame {
    WireFrame::Hello(Hello {
        proto_major: PROTO_MAJOR,
        proto_minor: PROTO_MINOR,
        caps: caps::SUPPORTED,
        link_id,
        device_name: device_name.into(),
        sas,
    })
}

fn check_version(hello: &Hello) -> Result<()> {
    if (MIN_SUPPORTED_PROTO_MAJOR..=PROTO_MAJOR).contains(&hello.proto_major) {
        return Ok(());
    }
    Err(TransportError::Remote {
        code: error_code::UNSUPPORTED_VERSION,
        detail: format!("protocol {} is not supported; this device speaks {PROTO_MAJOR}", hello.proto_major),
    })
}

async fn within_hello_timeout<T>(greet: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(HELLO_TIMEOUT, greet)
        .await
        .unwrap_or_else(|_| Err(TransportError::Unreachable("no greeting".into())))
}

async fn read_frame(recv: &mut quinn::RecvStream) -> Result<Option<WireFrame>> {
    match read_envelope(recv, MAX_CONTROL_FRAME_BYTES).await? {
        Some(raw) => Ok(Some(WireFrame::decode(raw)?)),
        None => Ok(None),
    }
}

/// The peer's public key as proven in the TLS handshake.
pub fn peer_key(connection: &quinn::Connection) -> Result<(Vec<u8>, SpkiHash)> {
    let certificates =
        connection.peer_identity().and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok());
    certificates
        .as_deref()
        .and_then(|chain| chain.first())
        .and_then(|leaf| extract_spki_from_cert(leaf).ok())
        .ok_or_else(|| TransportError::Protocol("peer presented no usable key".into()))
}

/// See [`derive_sas_code`]. There is no fallback: without key material there is no code to show.
pub fn sas_code(
    connection: &quinn::Connection,
    from_initiator: &[u8; 32],
    from_responder: &[u8; 32],
) -> Result<String> {
    let mut secret = [0; 32];
    connection
        .export_keying_material(&mut secret, EXPORTER_LABEL_SAS, b"nearlane")
        .map_err(|_| TransportError::Protocol("no key material for the verification code".into()))?;
    Ok(derive_sas_code(&secret, from_initiator, from_responder))
}
