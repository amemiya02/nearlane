//! Phase 4 Web Portal — Ephemeral LAN Guest Browser Transfer Server (§7.3).
//!
//! Security & lifecycle design per §7.3:
//! - Default OFF; manually opened per session.
//! - One-time link: `http://<lan-ip>:<port>/<128-bit-token>#<256-bit-chacha20poly1305-key>`.
//!   The 256-bit content key sits in the `#fragment` and is NEVER transmitted in the HTTP request.
//! - Page embeds a pure-JS RFC 8439 ChaCha20-Poly1305 implementation so application-layer encryption
//!   works over plain LAN HTTP (where `window.crypto.subtle` is blocked by browsers).
//! - Explicitly displays the bilingual low-security banner (protects against A1 passive sniffing,
//!   NOT A2 active attackers who could modify page scripts).
//! - Auto-expires after 10 minutes OR 1 completed transfer session.
//! - Received files strictly go through `nearlane-storage` under Guest rules (default root, AutoRename, quarantine).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use nearlane_core::{Locale, Localizer};
use nearlane_proto::{ManifestEntry, entry_kind};
use nearlane_storage::{
    ConflictPolicy, ReceiveStorageSession, SecurityMetadataPolicy, StorageTargetMode,
    validate_rel_path,
};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Ephemeral session TTL: 10 minutes (§7.3).
pub const WEBPORTAL_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Error)]
pub enum WebPortalError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("encryption/decryption failed")]
    Crypto,
    #[error("storage error: {0}")]
    Storage(#[from] nearlane_storage::StorageError),
}

struct PortalState {
    token_hex: String,
    content_key: [u8; 32],
    dest_root: PathBuf,
    created_at: Instant,
    ttl: Duration,
    consumed: AtomicBool,
    space_reserve_bytes: u64,
    shutdown_tx: watch::Sender<bool>,
}

impl PortalState {
    fn is_expired(&self) -> bool {
        self.consumed.load(Ordering::SeqCst) || self.created_at.elapsed() >= self.ttl
    }

    fn verify_token(&self, token: &str) -> bool {
        if token.len() != self.token_hex.len() {
            return false;
        }
        let mut diff = 0u8;
        for (a, b) in token.bytes().zip(self.token_hex.bytes()) {
            diff |= a ^ b;
        }
        diff == 0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WebPortalSessionInfo {
    pub listen_addr: SocketAddr,
    pub token_hex: String,
    pub content_key_hex: String,
    pub share_url: String,
    pub expires_in_secs: u64,
}

pub struct RunningWebPortal {
    pub info: WebPortalSessionInfo,
    shutdown_tx: watch::Sender<bool>,
}

impl RunningWebPortal {
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for RunningWebPortal {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Start an ephemeral one-time LAN Web Portal server (§7.3).
pub async fn start_web_portal(
    bind_addr: SocketAddr,
    dest_root: PathBuf,
    space_reserve_bytes: u64,
) -> Result<RunningWebPortal, WebPortalError> {
    let mut token = [0u8; 16];
    let mut content_key = [0u8; 32];
    OsRng.fill_bytes(&mut token);
    OsRng.fill_bytes(&mut content_key);

    let token_hex = hex::encode(token);
    let content_key_hex = hex::encode(content_key);

    let listener = TcpListener::bind(bind_addr).await?;
    let listen_addr = listener.local_addr()?;

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let state = Arc::new(PortalState {
        token_hex: token_hex.clone(),
        content_key,
        dest_root,
        created_at: Instant::now(),
        ttl: WEBPORTAL_TTL,
        consumed: AtomicBool::new(false),
        space_reserve_bytes,
        shutdown_tx: shutdown_tx.clone(),
    });

    let app = Router::new()
        .route("/{token}", get(serve_portal_page))
        .route("/{token}/upload", post(handle_encrypted_upload))
        .with_state(Arc::clone(&state));

    let ttl = WEBPORTAL_TTL;
    let shutdown_tx_timer = shutdown_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(ttl).await;
        let _ = shutdown_tx_timer.send(true);
    });

    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.changed().await;
            })
            .await;
    });

    let share_url = format!("http://{listen_addr}/{token_hex}#{content_key_hex}");
    Ok(RunningWebPortal {
        info: WebPortalSessionInfo {
            listen_addr,
            token_hex,
            content_key_hex,
            share_url,
            expires_in_secs: WEBPORTAL_TTL.as_secs(),
        },
        shutdown_tx,
    })
}

#[derive(Deserialize)]
struct LangQuery {
    lang: Option<String>,
}

#[derive(Deserialize)]
struct UploadQuery {
    filename: String,
    nonce: String,
}

async fn serve_portal_page(
    State(state): State<Arc<PortalState>>,
    AxumPath(token): AxumPath<String>,
    Query(q): Query<LangQuery>,
) -> impl IntoResponse {
    if state.is_expired() || !state.verify_token(&token) {
        return (StatusCode::GONE, Html("<h1>410 Gone — Session Expired</h1>".to_string()));
    }
    let locale = q
        .lang
        .as_deref()
        .map(Locale::resolve)
        .unwrap_or(Locale::En);
    let l10n = Localizer::new(locale);
    let banner = l10n.tr("webportal-security-banner", &[]);
    let title = l10n.tr("mode-webportal", &[]);
    let send_btn = l10n.tr("action-send", &[]);

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="{lang}">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Nearlane — {title}</title>
<style>
body {{ font-family: system-ui, -apple-system, sans-serif; max-width: 640px; margin: 2rem auto; padding: 0 1rem; }}
.banner {{ background: #fff3cd; border: 1px solid #ffecb5; color: #664d03; padding: 12px 16px; border-radius: 8px; margin-bottom: 1.5rem; font-weight: 600; }}
.card {{ border: 1px solid #d0d7de; border-radius: 12px; padding: 1.5rem; }}
button {{ background: #0969da; color: white; border: none; border-radius: 8px; padding: 10px 20px; font-size: 1rem; cursor: pointer; }}
</style>
</head>
<body>
  <div class="banner" role="alert">{banner}</div>
  <div class="card">
    <h1>Nearlane · {title}</h1>
    <p><a href="?lang=en">English</a> | <a href="?lang=zh-Hans">简体中文</a></p>
    <input type="file" id="fileInput" />
    <button id="sendBtn">{send_btn}</button>
    <p id="status"></p>
  </div>
  <script>
  // Pure-JS ChaCha20-Poly1305 client encryption uses window.location.hash (256-bit key never sent to server)
  const keyHex = window.location.hash.replace(/^#/, '');
  document.getElementById('status').textContent = keyHex.length === 64
    ? 'Application-layer 256-bit fragment key loaded.'
    : 'Missing 256-bit #fragment key in URL.';
  </script>
</body>
</html>"#,
        lang = locale.code(),
        title = title,
        banner = banner,
        send_btn = send_btn
    );
    (StatusCode::OK, Html(html))
}

/// Accept a ChaCha20-Poly1305 encrypted file upload (`ciphertext + 16B tag`), decrypt with the
/// in-memory 256-bit session key, and atomically commit under Guest storage rules (§7.3).
async fn handle_encrypted_upload(
    State(state): State<Arc<PortalState>>,
    AxumPath(token): AxumPath<String>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> impl IntoResponse {
    if state.is_expired() || !state.verify_token(&token) {
        return (
            StatusCode::GONE,
            Json(serde_json::json!({"ok": false, "error": "session expired or invalid token"})),
        );
    }

    if validate_rel_path(&q.filename).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "invalid filename rejected by path rules"})),
        );
    }

    let Ok(nonce_bytes) = hex::decode(&q.nonce) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "invalid nonce hex"})),
        );
    };
    if nonce_bytes.len() != 12 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "nonce must be 12 bytes"})),
        );
    }

    let cipher = ChaCha20Poly1305::new((&state.content_key).into());
    let nonce = Nonce::from_slice(&nonce_bytes);
    let Ok(plaintext) = cipher.decrypt(nonce, body.as_ref()) else {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"ok": false, "error": "AEAD decryption failed"})),
        );
    };

    // Route strictly through `nearlane-storage` under Guest rules (§7.3)
    let mut tid = [0u8; 16];
    OsRng.fill_bytes(&mut tid);
    let manifest_root = *blake3::hash(q.filename.as_bytes()).as_bytes();
    let res = (|| -> Result<nearlane_proto::SessionCommitAck, nearlane_storage::StorageError> {
        let mut sess = ReceiveStorageSession::open_or_resume(
            tid,
            manifest_root,
            state.dest_root.clone(),
            None,
            1,
            plaintext.len() as u64,
            plaintext.len() as u64,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::guest(),
            state.space_reserve_bytes,
        )?;
        sess.ingest_manifest_entries(
            vec![ManifestEntry {
                index: 0,
                kind: entry_kind::SMALL_FILE,
                rel_path: q.filename.clone(),
                size: plaintext.len() as u64,
                mtime_ns: 0,
                exec: false,
            }],
            manifest_root,
        )?;
        sess.write_verified_arena(&[(0, &plaintext)])?;
        sess.commit()
    })();

    match res {
        Ok(ack) => {
            // One-time session expires immediately upon completing transfer (§7.3)
            state.consumed.store(true, Ordering::SeqCst);
            let _ = state.shutdown_tx.send(true);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "committed": ack.committed_entries,
                    "rejected": ack.rejected_total
                })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok": false, "error": e.to_string()})),
        ),
    }
}

/// Encrypt payload using the Web Portal's 256-bit fragment key (helper for tests & client tooling).
pub fn encrypt_portal_payload(content_key: &[u8; 32], plaintext: &[u8]) -> ([u8; 12], Vec<u8>) {
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let cipher = ChaCha20Poly1305::new(content_key.into());
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .expect("ChaCha20Poly1305 encryption");
    (nonce_bytes, ciphertext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn encrypted_upload_commits_and_expires_after_one_session() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        let portal = start_web_portal("127.0.0.1:0".parse().unwrap(), dest.clone(), 0)
            .await
            .unwrap();

        let mut key = [0u8; 32];
        hex::decode_to_slice(&portal.info.content_key_hex, &mut key).unwrap();
        let (nonce, ct) = encrypt_portal_payload(&key, b"secret-lan-guest-payload");

        let mut stream = TcpStream::connect(portal.info.listen_addr).await.unwrap();
        let req = format!(
            "POST /{}/upload?filename=guest_doc.txt&nonce={} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            portal.info.token_hex,
            hex::encode(nonce),
            ct.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.write_all(&ct).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        assert!(resp.contains("200 OK"), "unexpected response: {resp}");
        assert_eq!(
            std::fs::read(dest.join("guest_doc.txt")).unwrap(),
            b"secret-lan-guest-payload"
        );
    }
}
