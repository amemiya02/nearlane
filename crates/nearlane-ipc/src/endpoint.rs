//! Where the background service listens.

use std::path::PathBuf;

/// `NEARLANE_IPC_SOCK` if set, otherwise the usual place for this system. The native apps look in
/// the same places.
pub fn default_endpoint() -> PathBuf {
    if let Some(path) = std::env::var_os("NEARLANE_IPC_SOCK").filter(|path| !path.is_empty()) {
        return path.into();
    }
    if cfg!(windows) {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
        return format!(r"\\.\pipe\nearlane-{user}").into();
    }
    if cfg!(target_os = "macos") {
        // Paths of sockets must stay below 104 bytes.
        return dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("app.nearlane/d.sock");
    }
    #[cfg(unix)]
    let shared = std::env::temp_dir().join(format!("nearlane-{}", crate::user_id()));
    #[cfg(windows)]
    let shared = std::env::temp_dir();
    let runtime = dirs::runtime_dir().unwrap_or(shared);
    match std::env::var_os("FLATPAK_ID") {
        Some(_) => runtime.join("app/app.nearlane.Nearlane/daemon.sock"),
        None => runtime.join("nearlane/daemon.sock"),
    }
}
