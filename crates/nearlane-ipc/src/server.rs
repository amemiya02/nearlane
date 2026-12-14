//! Local IPC Server hosted by `nearlaned` across Unix sockets and Windows Named Pipes (§4.4).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nearlane_core::NearlaneEngine;
use nearlane_identity::SpkiHash;
use nearlane_proto::{MAX_CONTROL_FRAME_BYTES, read_envelope_async};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;
use tracing::{debug, warn};

use crate::IpcError;
#[cfg(unix)]
use crate::endpoint::{harden_unix_socket_permissions, prepare_unix_socket_path, verify_peer_uid};
use crate::protocol::{
    DaemonStatus, IPC_MAJOR, IPC_MIN_SUPPORTED_MAJOR, IPC_MINOR, IpcEventEnvelope, IpcHello,
    IpcRequest, IpcResponse, PairingStartInfo, SendOutcomeDto, decode_ipc_hello,
    decode_ipc_request, encode_ipc_event, encode_ipc_hello, encode_ipc_response, ipc_frame_type,
};

pub struct IpcServer {
    endpoint: PathBuf,
    shutdown_tx: watch::Sender<bool>,
}

impl IpcServer {
    #[cfg(unix)]
    pub fn bind_and_spawn(
        endpoint: PathBuf,
        engine: Arc<NearlaneEngine>,
    ) -> Result<Self, IpcError> {
        prepare_unix_socket_path(&endpoint)?;
        let listener = tokio::net::UnixListener::bind(&endpoint)?;
        harden_unix_socket_permissions(&endpoint)?;

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let ep_bg = endpoint.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _addr)) => {
                                let eng = Arc::clone(&engine);
                                tokio::spawn(async move {
                                    if let Err(e) = verify_peer_uid(&stream) {
                                        warn!("rejected unauthorized IPC client: {e}");
                                        return;
                                    }
                                    if let Err(e) = handle_ipc_stream(stream, eng).await {
                                        debug!("IPC client disconnected: {e}");
                                    }
                                });
                            }
                            Err(e) => warn!("IPC accept error: {e}"),
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&ep_bg);
        });

        Ok(Self {
            endpoint,
            shutdown_tx,
        })
    }

    #[cfg(windows)]
    pub fn bind_and_spawn(
        endpoint: PathBuf,
        engine: Arc<NearlaneEngine>,
    ) -> Result<Self, IpcError> {
        use tokio::net::windows::named_pipe::ServerOptions;

        // §4.4: First pipe instance MUST specify first_pipe_instance + reject_remote_clients!
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&endpoint)?;

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let ep_bg = endpoint.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    res = server.connect() => {
                        match res {
                            Ok(()) => {
                                let connected = server;
                                match ServerOptions::new()
                                    .reject_remote_clients(true)
                                    .create(&ep_bg)
                                {
                                    Ok(next) => server = next,
                                    Err(e) => {
                                        warn!("failed to create next named pipe instance: {e}");
                                        break;
                                    }
                                }
                                let eng = Arc::clone(&engine);
                                tokio::spawn(async move {
                                    if let Err(e) = handle_ipc_stream(connected, eng).await {
                                        debug!("Windows IPC client disconnected: {e}");
                                    }
                                });
                            }
                            Err(e) => warn!("named pipe connect error: {e}"),
                        }
                    }
                }
            }
        });

        Ok(Self {
            endpoint,
            shutdown_tx,
        })
    }

    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn handle_ipc_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    engine: Arc<NearlaneEngine>,
) -> Result<(), IpcError> {
    let raw_hello = read_envelope_async(&mut stream, MAX_CONTROL_FRAME_BYTES)
        .await?
        .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
    if raw_hello.frame_type != ipc_frame_type::HELLO {
        return Err(IpcError::Rpc("expected IpcHello".into()));
    }
    let client_hello = decode_ipc_hello(&raw_hello)?;
    if client_hello.ipc_major < IPC_MIN_SUPPORTED_MAJOR || client_hello.ipc_major > IPC_MAJOR {
        return Err(IpcError::UnsupportedVersion(client_hello.ipc_major));
    }

    let server_hello = IpcHello {
        ipc_major: client_hello.ipc_major,
        ipc_minor: IPC_MINOR,
        client_name: "nearlaned".into(),
    };
    stream.write_all(&encode_ipc_hello(&server_hello)?).await?;

    loop {
        let Some(raw) = read_envelope_async(&mut stream, MAX_CONTROL_FRAME_BYTES).await? else {
            break;
        };
        if raw.frame_type != ipc_frame_type::REQUEST {
            continue;
        }
        let req = decode_ipc_request(&raw)?;
        if matches!(req, IpcRequest::SubscribeEvents) {
            stream
                .write_all(&encode_ipc_response(&IpcResponse::Subscribed)?)
                .await?;
            let mut rx = engine.subscribe_events();
            while let Ok(ev) = rx.recv().await {
                let bytes = encode_ipc_event(&IpcEventEnvelope { event: ev })?;
                if stream.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            break;
        }

        let resp = dispatch_request(&engine, req).await;
        stream.write_all(&encode_ipc_response(&resp)?).await?;
    }

    Ok(())
}

async fn dispatch_request(engine: &NearlaneEngine, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Status => {
            let settings = engine.settings.read().clone();
            let queue_len = engine
                .store
                .list_queue_items()
                .map(|v| v.len())
                .unwrap_or(0);
            IpcResponse::Status(DaemonStatus {
                version: env!("CARGO_PKG_VERSION").to_string(),
                device_name: settings.device_name,
                device_id: engine.device_id().to_hex(),
                spki_hash: engine.spki_hash().to_hex(),
                key_storage: engine.key_storage_kind(),
                listen_port: engine.listen_addr.port(),
                visibility: settings.visibility,
                fleet_count: engine.fleet_members().len(),
                discovered_count: engine.discovered_peers().len(),
                pending_guest_count: engine.pending_guest_offers().len(),
                offline_queue_count: queue_len,
            })
        }
        IpcRequest::ListPeers => IpcResponse::Peers(engine.discovered_peers()),
        IpcRequest::SendFiles {
            target_addr,
            fleet_spki_hex,
            paths,
            follow_symlinks,
        } => {
            let Ok(addr) = target_addr.parse::<SocketAddr>() else {
                return IpcResponse::Error {
                    code: 400,
                    message: format!("invalid socket address: {target_addr}"),
                };
            };
            let pin = match fleet_spki_hex {
                Some(h) => match SpkiHash::from_hex(&h) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        return IpcResponse::Error {
                            code: 400,
                            message: e.to_string(),
                        };
                    }
                },
                None => None,
            };
            let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            match engine.send_files(addr, pin, path_bufs, follow_symlinks).await {
                Ok(res) => IpcResponse::SendOutcome(SendOutcomeDto {
                    transfer_id_hex: hex::encode(res.ack.transfer_id),
                    committed_entries: res.ack.committed_entries,
                    rejected_total: res.ack.rejected_total,
                    skipped_local: res.skipped_local,
                    bytes_sent: res.bytes_sent,
                    elapsed_secs: res.elapsed_secs,
                }),
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::SendText {
            target_addr,
            fleet_spki_hex,
            text,
            is_clipboard,
        } => {
            let Ok(addr) = target_addr.parse::<SocketAddr>() else {
                return IpcResponse::Error {
                    code: 400,
                    message: format!("invalid socket address: {target_addr}"),
                };
            };
            let pin = fleet_spki_hex
                .as_deref()
                .and_then(|h| SpkiHash::from_hex(h).ok());
            match engine.send_text(addr, pin, text, is_clipboard).await {
                Ok(res) => IpcResponse::SendOutcome(SendOutcomeDto {
                    transfer_id_hex: hex::encode(res.ack.transfer_id),
                    committed_entries: res.ack.committed_entries,
                    rejected_total: res.ack.rejected_total,
                    skipped_local: 0,
                    bytes_sent: res.bytes_sent,
                    elapsed_secs: res.elapsed_secs,
                }),
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::EnqueueOffline {
            target_spki_hex,
            target_device_name,
            paths,
        } => match SpkiHash::from_hex(&target_spki_hex) {
            Ok(spki) => {
                let pbufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
                match engine.enqueue_offline_transfer(spki, target_device_name, pbufs) {
                    Ok(item) => IpcResponse::QueueItems(vec![item]),
                    Err(e) => IpcResponse::Error {
                        code: 500,
                        message: e.to_string(),
                    },
                }
            }
            Err(e) => IpcResponse::Error {
                code: 400,
                message: e.to_string(),
            },
        },
        IpcRequest::PairOpen => {
            let payload = engine.open_pairing_window();
            IpcResponse::PairingStarted(PairingStartInfo {
                qr_uri: payload.encode_uri(),
                spki_hash: payload.spki_hash.to_hex(),
                expires_in_secs: nearlane_identity::PAIRING_TTL.as_secs(),
            })
        }
        IpcRequest::PairClose => {
            engine.close_pairing_window();
            IpcResponse::Ok
        }
        IpcRequest::PairJoinQr {
            qr_uri,
            override_addr,
        } => {
            let ov = override_addr.and_then(|s| s.parse::<SocketAddr>().ok());
            match engine.pair_via_qr(&qr_uri, ov).await {
                Ok(member) => IpcResponse::FleetMember(member),
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::PairRequest { target_addr } => {
            let Ok(addr) = target_addr.trim().parse::<SocketAddr>() else {
                return IpcResponse::Error {
                    code: 400,
                    message: format!("invalid socket address: {target_addr}"),
                };
            };
            match engine.request_sas_pairing(addr).await {
                Ok(member) => IpcResponse::FleetMember(member),
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::FleetList => IpcResponse::FleetMembers(engine.fleet_members()),
        IpcRequest::FleetRevoke { spki_hex } => match SpkiHash::from_hex(&spki_hex) {
            Ok(spki) => match engine.revoke_fleet_member(spki) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            },
            Err(e) => IpcResponse::Error {
                code: 400,
                message: e.to_string(),
            },
        },
        IpcRequest::GuestList => IpcResponse::GuestOffers(engine.pending_guest_offers()),
        IpcRequest::GuestRespond {
            offer_id,
            accept,
            block_peer,
        } => match engine.respond_guest_offer(&offer_id, accept, block_peer) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                code: 404,
                message: e.to_string(),
            },
        },
        IpcRequest::QueueList => match engine.store.list_queue_items() {
            Ok(items) => IpcResponse::QueueItems(items),
            Err(e) => IpcResponse::Error {
                code: 500,
                message: e.to_string(),
            },
        },
        IpcRequest::QueueCancel { queue_id } => match engine.store.remove_queue_item(&queue_id) {
            Ok(_) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                code: 500,
                message: e.to_string(),
            },
        },
        IpcRequest::History { limit } => match engine.store.list_history(limit) {
            Ok(h) => IpcResponse::History(h),
            Err(e) => IpcResponse::Error {
                code: 500,
                message: e.to_string(),
            },
        },
        IpcRequest::RecentTexts => IpcResponse::RecentTexts(engine.recent_texts()),
        IpcRequest::DismissText { transfer_id_hex } => {
            engine.dismiss_text(&transfer_id_hex);
            IpcResponse::Ok
        }
        IpcRequest::Transfers => IpcResponse::Transfers(engine.active_transfers()),
        IpcRequest::DismissTransfer { transfer_id_hex } => {
            engine.dismiss_transfer(&transfer_id_hex);
            IpcResponse::Ok
        }
        IpcRequest::SetVisibility { mode } => match engine.set_visibility(mode) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                code: 500,
                message: e.to_string(),
            },
        },
        IpcRequest::LinkDoctor => IpcResponse::Doctor(engine.link_doctor_report()),
        IpcRequest::DiagExport { output_path } => {
            match engine.export_diagnostics(Path::new(&output_path)) {
                Ok(p) => IpcResponse::DiagExported {
                    path: p.to_string_lossy().into_owned(),
                },
                Err(e) => IpcResponse::Error {
                    code: 500,
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::SubscribeEvents => IpcResponse::Subscribed,
    }
}
