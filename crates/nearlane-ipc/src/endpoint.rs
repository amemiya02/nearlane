//! Platform-Specific IPC Endpoints & Peer Credential Verification (§4.4).
//!
//! - Linux native: `$XDG_RUNTIME_DIR/nearlane/daemon.sock` (dir `0700`, sock `0600`, `SO_PEERCRED`)
//! - Linux Flatpak: `$XDG_RUNTIME_DIR/app/app.nearlane.Nearlane/daemon.sock`
//! - macOS: `~/Library/Group Containers/<TeamID>.app.nearlane.shared/d.sock` (`0600`, `LOCAL_PEERCRED`)
//!   (short filename `d.sock` stays safely under the 104-byte `sun_path` limit)
//! - Windows: `\\.\pipe\nearlane-<UserSID>`

use std::path::{Path, PathBuf};

use crate::IpcError;

/// Default IPC endpoint path for the current platform (§4.4).
/// Respects `NEARLANE_IPC_SOCK` environment override for testing and multi-instance runs.
pub fn default_ipc_endpoint() -> PathBuf {
    if let Ok(ov) = std::env::var("NEARLANE_IPC_SOCK") {
        if !ov.is_empty() {
            return PathBuf::from(ov);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let team_id = std::env::var("NEARLANE_APPLE_TEAM_ID")
                .unwrap_or_else(|_| "TEAMID".into());
            let group_dir = home
                .join("Library/Group Containers")
                .join(format!("{team_id}.app.nearlane.shared"));
            // If App Group container exists (sandboxed / signed build), use it per §4.4
            if group_dir.exists() {
                let candidate = group_dir.join("d.sock");
                if candidate.as_os_str().len() < 100 {
                    return candidate;
                }
            }
            // Stable user-private path shared cleanly between Finder .app, Agent, and CLI
            let cache_sock = home.join("Library/Caches/app.nearlane/d.sock");
            if cache_sock.as_os_str().len() < 100 {
                return cache_sock;
            }
        }
        std::env::temp_dir().join("nearlane-d.sock")
    }

    #[cfg(target_os = "linux")]
    {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        if std::env::var_os("FLATPAK_ID").is_some() {
            runtime.join("app/app.nearlane.Nearlane/daemon.sock")
        } else {
            runtime.join("nearlane/daemon.sock")
        }
    }

    #[cfg(target_os = "windows")]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
        PathBuf::from(format!(r"\\.\pipe\nearlane-{user}"))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        std::env::temp_dir().join("nearlane-d.sock")
    }
}

/// Prepare Unix socket parent directory (`0700`) and remove stale socket file if present.
#[cfg(unix)]
pub fn prepare_unix_socket_path(path: &Path) -> Result<(), IpcError> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

/// Set `0600` permissions on newly bound Unix domain socket (§4.4).
#[cfg(unix)]
pub fn harden_unix_socket_permissions(path: &Path) -> Result<(), IpcError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Verify connecting peer UID matches current daemon UID via `LOCAL_PEERCRED` (macOS) / `SO_PEERCRED` (Linux) (§4.4, A5).
#[cfg(unix)]
pub fn verify_peer_uid(stream: &tokio::net::UnixStream) -> Result<(), IpcError> {
    let cred = stream.peer_cred()?;
    let my_uid = unsafe { libc::geteuid() };
    if cred.uid() != my_uid {
        return Err(IpcError::Unauthorized(format!(
            "IPC peer UID {} does not match daemon UID {}",
            cred.uid(),
            my_uid
        )));
    }
    Ok(())
}
