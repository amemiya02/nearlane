//! Phase 4 LocalSend v2.1 Compatibility Gateway (`nearlane-compat-ls`) (§7.3).
//!
//! Strict invariants (§7.3):
//! - Targets LocalSend v2.1 exclusively (official latest published version).
//! - Default OFF; opt-in only.
//! - Handled strictly under Guest rules through the SAME `nearlane-storage` engine (path validation,
//!   quarantine, zero exec bits, AutoRename, default directory).
//! - Fleet devices NEVER fall back to LocalSend (prevents downgrade attacks).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use nearlane_identity::{FleetRoster, SpkiHash};
use nearlane_proto::{ManifestEntry, entry_kind};
use nearlane_storage::{
    ConflictPolicy, ReceiveStorageSession, SecurityMetadataPolicy, StorageTargetMode,
    validate_rel_path,
};
use parking_lot::{Mutex, RwLock};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::watch;

pub const LOCALSEND_PROTOCOL_VERSION: &str = "2.1";
pub const LOCALSEND_DEFAULT_PORT: u16 = 53317;

#[derive(Debug, Error)]
pub enum CompatError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Fleet devices are forbidden from falling back to LocalSend v2.1 (§7.3)")]
    FleetFallbackForbidden,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSendInfo {
    pub alias: String,
    pub version: String,
    pub device_model: String,
    pub device_type: String,
    pub fingerprint: String,
    pub download: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSendFileMeta {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    pub file_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadRequest {
    pub info: LocalSendInfo,
    pub files: HashMap<String, LocalSendFileMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadResponse {
    pub session_id: String,
    pub files: HashMap<String, String>, // fileId -> token
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadQuery {
    session_id: String,
    file_id: String,
    token: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelQuery {
    session_id: String,
}

struct ActiveLocalSendSession {
    storage: Option<ReceiveStorageSession>,
    file_tokens: HashMap<String, (u32, String)>, // file_id -> (manifest_index, token)
    remaining_files: usize,
}

struct GatewayState {
    info: LocalSendInfo,
    dest_root: PathBuf,
    space_reserve_bytes: u64,
    roster: Option<Arc<RwLock<FleetRoster>>>,
    sessions: Mutex<HashMap<String, ActiveLocalSendSession>>,
}

/// Guard enforcing §7.3: Fleet devices NEVER fall back to LocalSend v2.1.
pub fn assert_not_fleet_fallback(
    roster: &FleetRoster,
    peer_spki: &SpkiHash,
) -> Result<(), CompatError> {
    if roster.is_trusted_member(peer_spki) {
        return Err(CompatError::FleetFallbackForbidden);
    }
    Ok(())
}

pub struct RunningLocalSendGateway {
    pub listen_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
}

impl RunningLocalSendGateway {
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for RunningLocalSendGateway {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Start the LocalSend v2.1 Guest-only HTTP compatibility gateway (§7.3).
pub async fn start_localsend_gateway(
    bind_addr: SocketAddr,
    alias: String,
    fingerprint: String,
    dest_root: PathBuf,
    roster: Option<Arc<RwLock<FleetRoster>>>,
    space_reserve_bytes: u64,
) -> Result<RunningLocalSendGateway, CompatError> {
    let listener = TcpListener::bind(bind_addr).await?;
    let listen_addr = listener.local_addr()?;

    let state = Arc::new(GatewayState {
        info: LocalSendInfo {
            alias,
            version: LOCALSEND_PROTOCOL_VERSION.into(),
            device_model: "Nearlane".into(),
            device_type: "desktop".into(),
            fingerprint,
            download: false,
        },
        dest_root,
        space_reserve_bytes,
        roster,
        sessions: Mutex::new(HashMap::new()),
    });

    let app = Router::new()
        .route("/api/localsend/v2/info", get(handle_info))
        .route("/api/localsend/v2/register", post(handle_register))
        .route("/api/localsend/v2/prepare-upload", post(handle_prepare_upload))
        .route("/api/localsend/v2/upload", post(handle_upload))
        .route("/api/localsend/v2/cancel", post(handle_cancel))
        .with_state(state);

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.changed().await;
            })
            .await;
    });

    Ok(RunningLocalSendGateway {
        listen_addr,
        shutdown_tx,
    })
}

async fn handle_info(State(state): State<Arc<GatewayState>>) -> Json<LocalSendInfo> {
    Json(state.info.clone())
}

async fn handle_register(
    State(state): State<Arc<GatewayState>>,
    Json(_peer): Json<LocalSendInfo>,
) -> Json<LocalSendInfo> {
    Json(state.info.clone())
}

async fn handle_prepare_upload(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<PrepareUploadRequest>,
) -> impl IntoResponse {
    // Reject if sender claims a Fleet SPKI fingerprint (Fleet never falls back to LocalSend §7.3)
    if let Some(ref roster) = state.roster {
        if let Ok(spki) = SpkiHash::from_hex(&req.info.fingerprint) {
            if roster.read().is_trusted_member(&spki) {
                return (
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({"error": "fleet devices must use native Nearlane protocol"})),
                );
            }
        }
    }

    let mut tid = [0u8; 16];
    OsRng.fill_bytes(&mut tid);
    let session_id = hex::encode(tid);

    let mut entries = Vec::new();
    let mut tokens_out = HashMap::new();
    let mut file_tokens = HashMap::new();
    let mut total_bytes = 0u64;
    let mut max_file_bytes = 0u64;

    for (idx, (fid, meta)) in req.files.into_iter().enumerate() {
        if validate_rel_path(&meta.file_name).is_err() {
            continue;
        }
        let mut tok = [0u8; 16];
        OsRng.fill_bytes(&mut tok);
        let tok_hex = hex::encode(tok);
        total_bytes = total_bytes.saturating_add(meta.size);
        max_file_bytes = max_file_bytes.max(meta.size);
        entries.push(ManifestEntry {
            index: idx as u32,
            kind: entry_kind::SMALL_FILE,
            rel_path: meta.file_name,
            size: meta.size,
            mtime_ns: 0,
            exec: false,
        });
        file_tokens.insert(fid.clone(), (idx as u32, tok_hex.clone()));
        tokens_out.insert(fid, tok_hex);
    }

    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "no valid files"})),
        );
    }

    let manifest_root = *blake3::hash(session_id.as_bytes()).as_bytes();
    let mut storage = match ReceiveStorageSession::open_or_resume(
        tid,
        manifest_root,
        state.dest_root.clone(),
        None,
        entries.len() as u64,
        total_bytes,
        max_file_bytes,
        StorageTargetMode::NativeAtomic,
        ConflictPolicy::AutoRename,
        SecurityMetadataPolicy::guest(),
        state.space_reserve_bytes,
    ) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INSUFFICIENT_STORAGE,
                Json(serde_json::json!({"error": e.to_string()})),
            );
        }
    };

    if let Err(e) = storage.ingest_manifest_entries(entries, manifest_root) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        );
    }

    let remaining = file_tokens.len();
    state.sessions.lock().insert(
        session_id.clone(),
        ActiveLocalSendSession {
            storage: Some(storage),
            file_tokens,
            remaining_files: remaining,
        },
    );

    (
        StatusCode::OK,
        Json(serde_json::to_value(PrepareUploadResponse {
            session_id,
            files: tokens_out,
        })
        .unwrap()),
    )
}

async fn handle_upload(
    State(state): State<Arc<GatewayState>>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> impl IntoResponse {
    let mut map = state.sessions.lock();
    let Some(sess) = map.get_mut(&q.session_id) else {
        return StatusCode::NOT_FOUND;
    };
    let Some((file_index, expected_tok)) = sess.file_tokens.remove(&q.file_id) else {
        return StatusCode::FORBIDDEN;
    };
    if expected_tok != q.token {
        return StatusCode::FORBIDDEN;
    }

    if let Some(ref mut storage) = sess.storage {
        if storage.write_verified_arena(&[(file_index, &body)]).is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }

    sess.remaining_files = sess.remaining_files.saturating_sub(1);
    if sess.remaining_files == 0 {
        if let Some(storage) = sess.storage.take() {
            if storage.commit().is_err() {
                return StatusCode::INTERNAL_SERVER_ERROR;
            }
        }
        map.remove(&q.session_id);
    }
    StatusCode::OK
}

async fn handle_cancel(
    State(state): State<Arc<GatewayState>>,
    Query(q): Query<CancelQuery>,
) -> impl IntoResponse {
    if let Some(mut sess) = state.sessions.lock().remove(&q.session_id) {
        if let Some(storage) = sess.storage.take() {
            let _ = storage.discard_on_user_cancel();
        }
    }
    StatusCode::OK
}
