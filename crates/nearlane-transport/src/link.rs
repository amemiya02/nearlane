//! Multi-Path `Link`: primary + secondary connections, `PathAttach` HMAC binding,
//! and primary control-stream failover (`ControlResume`) (§5.3).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use nearlane_identity::{
    SpkiHash, compute_path_binding_proof, verify_path_binding_proof,
};
use nearlane_proto::{
    ControlResume, Hello, MAX_CONTROL_FRAME_BYTES, PathAttach, PathDown, WireFrame,
    read_envelope_async, write_envelope_async,
};
use parking_lot::RwLock;
use tokio::sync::Mutex;

use crate::TransportError;
use crate::endpoint::{export_path_binding_key, peer_spki_from_connection};

/// Maximum total QUIC connections per Link (§5.3).
pub const MAX_PATHS_PER_LINK: usize = 8;
/// Consecutive probe timeouts before declaring a path down (§5.6).
pub const PATH_PROBE_TIMEOUT_LIMIT: u32 = 3;

/// Per-path health & EMA throughput tracking.
#[derive(Debug, Clone)]
pub struct PathMetrics {
    pub path_id: u32,
    pub label: String,
    pub connected_at: Instant,
    pub ema_bytes_per_sec: f64,
    pub consecutive_probe_timeouts: u32,
    pub alive: bool,
}

impl PathMetrics {
    pub fn new(path_id: u32, label: String) -> Self {
        Self {
            path_id,
            label,
            connected_at: Instant::now(),
            // Initial optimistic baseline 10 MiB/s so new paths receive immediate work
            ema_bytes_per_sec: 10.0 * 1024.0 * 1024.0,
            consecutive_probe_timeouts: 0,
            alive: true,
        }
    }

    /// Update EMA throughput with a newly completed chunk/arena transfer observation.
    pub fn record_transfer(&mut self, bytes: u64, elapsed_secs: f64) {
        let clamped_secs = elapsed_secs.max(0.0001);
        let sample = (bytes as f64) / clamped_secs;
        const ALPHA: f64 = 0.3;
        self.ema_bytes_per_sec = ALPHA * sample + (1.0 - ALPHA) * self.ema_bytes_per_sec;
        self.consecutive_probe_timeouts = 0;
    }

    pub fn record_probe_timeout(&mut self) -> bool {
        self.consecutive_probe_timeouts += 1;
        if self.consecutive_probe_timeouts >= PATH_PROBE_TIMEOUT_LIMIT {
            self.alive = false;
            true
        } else {
            false
        }
    }
}

/// One QUIC connection belonging to a multi-path `Link`.
pub struct PathHandle {
    pub path_id: u32,
    pub connection: quinn::Connection,
    pub control_send: Mutex<quinn::SendStream>,
    pub control_recv: Mutex<quinn::RecvStream>,
    pub tls_exporter: [u8; 32],
    pub metrics: RwLock<PathMetrics>,
}

impl PathHandle {
    pub async fn send_control(&self, frame: &WireFrame) -> Result<(), TransportError> {
        let mut send = self.control_send.lock().await;
        let bytes = frame.encode()?;
        send.write_all(&bytes).await?;
        Ok(())
    }

    pub async fn recv_control(&self) -> Result<Option<WireFrame>, TransportError> {
        let mut recv = self.control_recv.lock().await;
        loop {
            let Some(raw) = read_envelope_async(&mut *recv, MAX_CONTROL_FRAME_BYTES).await? else {
                return Ok(None);
            };
            let decoded = WireFrame::decode(raw)?;
            if matches!(decoded, WireFrame::UnknownNonCritical { .. }) {
                continue;
            }
            return Ok(Some(decoded));
        }
    }
}

/// A multi-path logical Link between two Nearlane devices (§5.3).
pub struct MultiPathLink {
    pub link_id: [u8; 16],
    pub peer_spki_hash: SpkiHash,
    pub peer_device_name: String,
    pub negotiated_caps: u64,
    primary_path_id: RwLock<u32>,
    paths: RwLock<HashMap<u32, Arc<PathHandle>>>,
    next_path_id: RwLock<u32>,
    last_acked_ctrl_seq: RwLock<u64>,
}

impl MultiPathLink {
    /// Construct a `MultiPathLink` from an already-accepted primary `PathHandle`.
    pub fn from_accepted_primary(
        link_id: [u8; 16],
        peer_spki_hash: SpkiHash,
        peer_device_name: String,
        negotiated_caps: u64,
        primary: Arc<PathHandle>,
    ) -> Arc<Self> {
        let pid = primary.path_id;
        let mut paths = HashMap::new();
        paths.insert(pid, primary);
        Arc::new(Self {
            link_id,
            peer_spki_hash,
            peer_device_name,
            negotiated_caps,
            primary_path_id: RwLock::new(pid),
            paths: RwLock::new(paths),
            next_path_id: RwLock::new(pid + 1),
            last_acked_ctrl_seq: RwLock::new(0),
        })
    }

    /// Establish a Link as initiator on a primary QUIC connection (performs `Hello` handshake).
    pub async fn initiate_primary(
        conn: quinn::Connection,
        local_device_name: String,
        local_caps: u64,
        label: String,
    ) -> Result<Arc<Self>, TransportError> {
        let (_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
        let exporter = export_path_binding_key(&conn)?;

        let mut link_id = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut link_id);

        let (mut send, mut recv) = conn.open_bi().await?;
        let hello = Hello {
            proto_major: nearlane_proto::PROTO_MAJOR,
            proto_minor: nearlane_proto::PROTO_MINOR,
            caps: local_caps,
            link_id,
            device_name: local_device_name,
        };
        write_envelope_async(&mut send, nearlane_proto::frame_type::HELLO, &hello, MAX_CONTROL_FRAME_BYTES)
            .await?;

        let raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        let peer_hello = match WireFrame::decode(raw)? {
            WireFrame::Hello(h) => h,
            WireFrame::Error(e) => {
                return Err(TransportError::RemoteError {
                    code: e.code,
                    detail: e.detail,
                });
            }
            other => {
                return Err(TransportError::PathBindingFailed(format!(
                    "expected Hello, got {:?}",
                    other.frame_type_id()
                )));
            }
        };

        if peer_hello.link_id != link_id {
            return Err(TransportError::PathBindingFailed("peer failed to echo link_id".into()));
        }

        let path0 = Arc::new(PathHandle {
            path_id: 0,
            connection: conn,
            control_send: Mutex::new(send),
            control_recv: Mutex::new(recv),
            tls_exporter: exporter,
            metrics: RwLock::new(PathMetrics::new(0, label)),
        });

        let mut paths = HashMap::new();
        paths.insert(0, path0);

        Ok(Arc::new(Self {
            link_id,
            peer_spki_hash,
            peer_device_name: peer_hello.device_name,
            negotiated_caps: local_caps & peer_hello.caps,
            primary_path_id: RwLock::new(0),
            paths: RwLock::new(paths),
            next_path_id: RwLock::new(1),
            last_acked_ctrl_seq: RwLock::new(0),
        }))
    }

    /// Accept the primary connection on the responder side (handles `Hello` handshake).
    pub async fn accept_primary(
        conn: quinn::Connection,
        local_device_name: String,
        local_caps: u64,
        label: String,
    ) -> Result<(Arc<Self>, Option<PathAttach>), TransportError> {
        let (_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
        let exporter = export_path_binding_key(&conn)?;
        let (mut send, mut recv) = conn.accept_bi().await?;

        let raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;

        match WireFrame::decode(raw)? {
            WireFrame::Hello(peer_hello) => {
                if peer_hello.proto_major < nearlane_proto::MIN_SUPPORTED_PROTO_MAJOR
                    || peer_hello.proto_major > nearlane_proto::PROTO_MAJOR
                {
                    let err = nearlane_proto::ErrorFrame {
                        code: nearlane_proto::error_code::UNSUPPORTED_VERSION,
                        transfer_id: None,
                        detail: format!(
                            "unsupported proto major {}; supported {}",
                            peer_hello.proto_major,
                            nearlane_proto::PROTO_MAJOR
                        ),
                    };
                    let _ = write_envelope_async(
                        &mut send,
                        nearlane_proto::frame_type::ERROR,
                        &err,
                        MAX_CONTROL_FRAME_BYTES,
                    )
                    .await;
                    return Err(TransportError::RemoteError {
                        code: err.code,
                        detail: err.detail,
                    });
                }

                let reply = Hello {
                    proto_major: nearlane_proto::PROTO_MAJOR,
                    proto_minor: nearlane_proto::PROTO_MINOR,
                    caps: local_caps,
                    link_id: peer_hello.link_id,
                    device_name: local_device_name,
                };
                write_envelope_async(
                    &mut send,
                    nearlane_proto::frame_type::HELLO,
                    &reply,
                    MAX_CONTROL_FRAME_BYTES,
                )
                .await?;

                let path0 = Arc::new(PathHandle {
                    path_id: 0,
                    connection: conn,
                    control_send: Mutex::new(send),
                    control_recv: Mutex::new(recv),
                    tls_exporter: exporter,
                    metrics: RwLock::new(PathMetrics::new(0, label)),
                });
                let mut paths = HashMap::new();
                paths.insert(0, path0);

                let link = Arc::new(Self {
                    link_id: peer_hello.link_id,
                    peer_spki_hash,
                    peer_device_name: peer_hello.device_name,
                    negotiated_caps: local_caps & peer_hello.caps,
                    primary_path_id: RwLock::new(0),
                    paths: RwLock::new(paths),
                    next_path_id: RwLock::new(1),
                    last_acked_ctrl_seq: RwLock::new(0),
                });
                Ok((link, None))
            }
            WireFrame::PathAttach(attach) => {
                // Caller should attach this connection to an existing link via `accept_secondary_path`
                // Return placeholder error? Better: let dedicated helper `classify_incoming_connection` handle it.
                let _ = (send, recv, exporter);
                Err(TransportError::PathBindingFailed(format!(
                    "received PathAttach for link {} on accept_primary",
                    hex::encode(attach.link_id)
                )))
            }
            other => Err(TransportError::PathBindingFailed(format!(
                "unexpected initial frame 0x{:x}",
                other.frame_type_id()
            ))),
        }
    }

    /// Initiator attaches a secondary QUIC connection to this Link with HMAC binding proof (§5.3).
    pub async fn attach_secondary(
        &self,
        conn: quinn::Connection,
        label: String,
    ) -> Result<u32, TransportError> {
        if self.paths.read().len() >= MAX_PATHS_PER_LINK {
            return Err(TransportError::PathBindingFailed(
                "maximum paths per link reached".into(),
            ));
        }
        let (_spki_der, peer_hash) = peer_spki_from_connection(&conn)?;
        if peer_hash != self.peer_spki_hash {
            return Err(TransportError::PathBindingFailed(
                "secondary connection peer SPKI differs from primary".into(),
            ));
        }

        let primary = self.primary_path()?;
        let secondary_exporter = export_path_binding_key(&conn)?;
        let binding_proof = compute_path_binding_proof(&primary.tls_exporter, &secondary_exporter);

        let path_id = {
            let mut next = self.next_path_id.write();
            let id = *next;
            *next += 1;
            id
        };

        let (mut send, recv) = conn.open_bi().await?;
        let attach = PathAttach {
            link_id: self.link_id,
            path_id,
            binding_proof,
        };
        write_envelope_async(
            &mut send,
            nearlane_proto::frame_type::PATH_ATTACH,
            &attach,
            MAX_CONTROL_FRAME_BYTES,
        )
        .await?;

        let handle = Arc::new(PathHandle {
            path_id,
            connection: conn,
            control_send: Mutex::new(send),
            control_recv: Mutex::new(recv),
            tls_exporter: secondary_exporter,
            metrics: RwLock::new(PathMetrics::new(path_id, label)),
        });
        self.paths.write().insert(path_id, handle);
        Ok(path_id)
    }

    /// Responder verifies and attaches an incoming secondary connection after reading `PathAttach` (§5.3).
    pub fn verify_and_accept_secondary(
        &self,
        conn: quinn::Connection,
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        attach: &PathAttach,
        label: String,
    ) -> Result<u32, TransportError> {
        if attach.link_id != self.link_id {
            return Err(TransportError::PathBindingFailed("link_id mismatch".into()));
        }
        if self.paths.read().len() >= MAX_PATHS_PER_LINK {
            return Err(TransportError::PathBindingFailed("max paths exceeded".into()));
        }
        // Check #1: peer SPKI MUST match primary (§5.3)
        let (_spki_der, peer_hash) = peer_spki_from_connection(&conn)?;
        if peer_hash != self.peer_spki_hash {
            return Err(TransportError::PathBindingFailed(
                "secondary peer SPKI mismatch".into(),
            ));
        }
        // Check #2: HMAC binding proof MUST verify against primary TLS exporter (§5.3)
        let primary = self.primary_path()?;
        let secondary_exporter = export_path_binding_key(&conn)?;
        if !verify_path_binding_proof(
            &primary.tls_exporter,
            &secondary_exporter,
            &attach.binding_proof,
        ) {
            return Err(TransportError::PathBindingFailed(
                "invalid PathAttach HMAC binding proof".into(),
            ));
        }

        let handle = Arc::new(PathHandle {
            path_id: attach.path_id,
            connection: conn,
            control_send: Mutex::new(send),
            control_recv: Mutex::new(recv),
            tls_exporter: secondary_exporter,
            metrics: RwLock::new(PathMetrics::new(attach.path_id, label)),
        });
        self.paths.write().insert(attach.path_id, handle);
        Ok(attach.path_id)
    }

    pub fn primary_path(&self) -> Result<Arc<PathHandle>, TransportError> {
        let pid = *self.primary_path_id.read();
        self.paths
            .read()
            .get(&pid)
            .cloned()
            .ok_or(TransportError::NoLivePaths)
    }

    pub fn get_path(&self, path_id: u32) -> Option<Arc<PathHandle>> {
        self.paths.read().get(&path_id).cloned()
    }

    pub fn live_paths(&self) -> Vec<Arc<PathHandle>> {
        self.paths
            .read()
            .values()
            .filter(|p| p.metrics.read().alive)
            .cloned()
            .collect()
    }

    /// Mark a path down and, if it was the primary path, fail over the control stream to the
    /// longest-lived surviving secondary path and send `ControlResume` (§5.3, §5.6).
    pub async fn mark_path_down(&self, failed_path_id: u32) -> Result<Option<u32>, TransportError> {
        if let Some(p) = self.paths.read().get(&failed_path_id) {
            p.metrics.write().alive = false;
        }

        let was_primary = *self.primary_path_id.read() == failed_path_id;
        if was_primary {
            // Select longest-lived surviving secondary path (earliest `connected_at`) (§5.3)
            let candidate = {
                let paths = self.paths.read();
                paths
                    .values()
                    .filter(|p| p.path_id != failed_path_id && p.metrics.read().alive)
                    .min_by_key(|p| p.metrics.read().connected_at)
                    .cloned()
            };
            let Some(new_primary) = candidate else {
                return Err(TransportError::NoLivePaths);
            };
            let new_pid = new_primary.path_id;
            *self.primary_path_id.write() = new_pid;

            let seq = *self.last_acked_ctrl_seq.read();
            let resume = WireFrame::ControlResume(ControlResume {
                link_id: self.link_id,
                last_acked_ctrl_seq: seq,
            });
            new_primary.send_control(&resume).await?;
            let down = WireFrame::PathDown(PathDown {
                link_id: self.link_id,
                path_id: failed_path_id,
            });
            let _ = new_primary.send_control(&down).await;
            return Ok(Some(new_pid));
        } else if let Ok(primary) = self.primary_path() {
            let down = WireFrame::PathDown(PathDown {
                link_id: self.link_id,
                path_id: failed_path_id,
            });
            let _ = primary.send_control(&down).await;
        }

        Ok(None)
    }

    pub fn close_all(&self, reason: &[u8]) {
        for p in self.paths.read().values() {
            p.connection.close(0u32.into(), reason);
        }
    }
}

/// Incoming QUIC connection classification on responder side (either a new Primary Link or a Secondary `PathAttach`).
pub enum IncomingConnectionKind {
    Primary {
        conn: quinn::Connection,
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        hello: Hello,
        peer_spki_hash: SpkiHash,
        tls_exporter: [u8; 32],
    },
    Secondary {
        conn: quinn::Connection,
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        attach: PathAttach,
    },
}

/// Inspect the first frame of a newly accepted QUIC connection to route Primary vs Secondary `PathAttach`.
pub async fn classify_incoming_connection(
    conn: quinn::Connection,
) -> Result<IncomingConnectionKind, TransportError> {
    let (_spki_der, peer_spki_hash) = peer_spki_from_connection(&conn)?;
    let tls_exporter = export_path_binding_key(&conn)?;
    let (send, mut recv) = conn.accept_bi().await?;
    let raw = read_envelope_async(&mut recv, MAX_CONTROL_FRAME_BYTES)
        .await?
        .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
    match WireFrame::decode(raw)? {
        WireFrame::Hello(hello) => Ok(IncomingConnectionKind::Primary {
            conn,
            send,
            recv,
            hello,
            peer_spki_hash,
            tls_exporter,
        }),
        WireFrame::PathAttach(attach) => Ok(IncomingConnectionKind::Secondary {
            conn,
            send,
            recv,
            attach,
        }),
        other => Err(TransportError::PathBindingFailed(format!(
            "unexpected initial control frame 0x{:x}",
            other.frame_type_id()
        ))),
    }
}
