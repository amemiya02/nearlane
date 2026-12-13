//! Mobile FFI Bindings (Swift XCFramework / iOS & Kotlin JNI / Android) (§3.2, §4.2, §4.3).
//!
//! - Hosts `NearlaneEngine` inside iOS main App or Android `connectedDevice` foreground Service.
//! - Implements iOS App Group lock-free state sharing (§4.2):
//!   - Main App writes atomic read-only Fleet snapshot (`fleet_snapshot.json`) into App Group.
//!   - Share Extension reads snapshot (NEVER opens `redb`!) and writes handoff/progress files into `Outbox/`.
//!   - Share Extension direct-send threshold policy: `<= 1 GiB` and `<= 200` items (S1 calibration parameter).

use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nearlane_core::{EngineConfig, NearlaneEngine};
use nearlane_identity::{FleetMember, SpkiHash};
use serde::{Deserialize, Serialize};

/// iOS Share Extension direct-send ceiling: 1 GiB & 200 items (§4.2, S1 calibration parameter).
pub const SHARE_EXT_DIRECT_MAX_BYTES: u64 = 1024 * 1024 * 1024;
pub const SHARE_EXT_DIRECT_MAX_ITEMS: usize = 200;

/// Read-only Fleet snapshot written atomically by iOS main App into App Group container (§4.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppGroupFleetSnapshot {
    pub schema_version: u32,
    pub local_device_name: String,
    pub local_spki_hex: String,
    pub updated_at_ms: i64,
    pub members: Vec<FleetSnapshotMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSnapshotMember {
    pub device_name: String,
    pub spki_hex: String,
    pub last_known_addrs: Vec<String>,
}

/// Independent handoff / direct-send resume file written by iOS Share Extension into `Outbox/` (§4.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareOutboxRecord {
    pub transfer_id_hex: String,
    pub target_spki_hex: Option<String>,
    pub target_device_name: String,
    pub staged_relative_paths: Vec<String>,
    pub total_bytes: u64,
    pub completed: bool,
    pub created_at_ms: i64,
}

/// Evaluate whether an iOS Share Extension task qualifies for in-place direct send vs handoff to main App (§4.2).
pub fn should_share_extension_direct_send(
    target_reachable: bool,
    item_count: usize,
    total_bytes: u64,
) -> bool {
    target_reachable
        && item_count > 0
        && item_count <= SHARE_EXT_DIRECT_MAX_ITEMS
        && total_bytes <= SHARE_EXT_DIRECT_MAX_BYTES
}

/// Atomically write the read-only Fleet snapshot file into `app_group_dir/fleet_snapshot.json` (§4.2).
/// Never holds a file lock across suspension.
pub fn write_fleet_snapshot_atomic(
    app_group_dir: &Path,
    local_device_name: &str,
    local_spki: SpkiHash,
    members: &[FleetMember],
) -> std::io::Result<PathBuf> {
    fs::create_dir_all(app_group_dir)?;
    let snap = AppGroupFleetSnapshot {
        schema_version: 1,
        local_device_name: local_device_name.to_string(),
        local_spki_hex: local_spki.to_hex(),
        updated_at_ms: nearlane_identity::now_unix_ms(),
        members: members
            .iter()
            .filter(|m| m.spki_hash != local_spki)
            .map(|m| FleetSnapshotMember {
                device_name: m.device_name.clone(),
                spki_hex: m.spki_hash.to_hex(),
                last_known_addrs: Vec::new(),
            })
            .collect(),
    };
    let tmp = app_group_dir.join(".fleet_snapshot.tmp");
    let dst = app_group_dir.join("fleet_snapshot.json");
    fs::write(&tmp, serde_json::to_vec_pretty(&snap).unwrap())?;
    fs::rename(&tmp, &dst)?;
    Ok(dst)
}

/// Read the read-only Fleet snapshot from the App Group container (used by iOS Share Extension).
pub fn read_fleet_snapshot(app_group_dir: &Path) -> std::io::Result<AppGroupFleetSnapshot> {
    let bytes = fs::read(app_group_dir.join("fleet_snapshot.json"))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Write an independent handoff record into `app_group_dir/Outbox/<transfer_id>.json` (§4.2).
pub fn write_outbox_record(
    app_group_dir: &Path,
    record: &ShareOutboxRecord,
) -> std::io::Result<PathBuf> {
    let outbox = app_group_dir.join("Outbox");
    fs::create_dir_all(&outbox)?;
    let tmp = outbox.join(format!(".{}.tmp", record.transfer_id_hex));
    let dst = outbox.join(format!("{}.json", record.transfer_id_hex));
    fs::write(&tmp, serde_json::to_vec_pretty(record).unwrap())?;
    fs::rename(&tmp, &dst)?;
    Ok(dst)
}

/// Drain all pending Share Extension handoff records when iOS main App resumes (§4.2).
pub fn drain_outbox_records(app_group_dir: &Path) -> std::io::Result<Vec<ShareOutboxRecord>> {
    let outbox = app_group_dir.join("Outbox");
    if !outbox.exists() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(&outbox)? {
        let entry = entry?;
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(bytes) = fs::read(&p) {
            if let Ok(rec) = serde_json::from_slice::<ShareOutboxRecord>(&bytes) {
                records.push(rec);
                let _ = fs::remove_file(&p);
            }
        }
    }
    Ok(records)
}

/// Opaque handle bridging `NearlaneEngine` + dedicated Tokio runtime to Swift/Kotlin.
pub struct MobileNodeHandle {
    runtime: tokio::runtime::Runtime,
    engine: Arc<NearlaneEngine>,
}

/// Start an embedded mobile `NearlaneEngine` (no idle keepalive on mobile per §5.3).
///
/// # Safety
/// `data_dir` and `device_name` must be valid null-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_start(
    data_dir: *const c_char,
    device_name: *const c_char,
    enable_mdns: bool,
) -> *mut MobileNodeHandle {
    if data_dir.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(dir_str) = unsafe { CStr::from_ptr(data_dir) }.to_str() else {
        return std::ptr::null_mut();
    };
    let name = if device_name.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(device_name) }
            .to_str()
            .ok()
            .map(String::from)
    };

    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    else {
        return std::ptr::null_mut();
    };

    let cfg = EngineConfig {
        data_dir: PathBuf::from(dir_str),
        bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        listen_port: Some(0),
        device_name: name,
        enable_mdns,
        // §5.3: Mobile does NOT keep idle connections alive
        enable_keepalive: false,
        space_reserve_bytes: nearlane_storage::DEFAULT_SPACE_RESERVE_BYTES,
    };

    match runtime.block_on(NearlaneEngine::start(cfg)) {
        Ok(engine) => Box::into_raw(Box::new(MobileNodeHandle { runtime, engine })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Stop and release a `MobileNodeHandle`.
///
/// # Safety
/// `handle` must be a pointer returned by `nearlane_mobile_start` and not already freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_stop(handle: *mut MobileNodeHandle) {
    if !handle.is_null() {
        let boxed = unsafe { Box::from_raw(handle) };
        boxed.engine.endpoint.close(0u32.into(), b"mobile-stop");
        drop(boxed);
    }
}

/// Return current node status JSON (`listen_port`, `device_id`, `spki_hash`, `fleet_count`, `peers`).
/// Free returned string with `nearlane_mobile_free_string`.
///
/// # Safety
/// `handle` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_status_json(handle: *const MobileNodeHandle) -> *mut c_char {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let node = unsafe { &*handle };
    let settings = node.engine.settings.read().clone();
    let val = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "device_name": settings.device_name,
        "device_id": node.engine.device_id().to_hex(),
        "spki_hash": node.engine.spki_hash().to_hex(),
        "listen_port": node.engine.listen_addr.port(),
        "fleet_count": node.engine.fleet_members().len(),
        "peers": node.engine.discovered_peers(),
        "pending_guest_offers": node.engine.pending_guest_offers(),
    });
    CString::new(val.to_string())
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Open a 120-second pairing window and return QR URI string. Free with `nearlane_mobile_free_string`.
///
/// # Safety
/// `handle` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_pair_open(handle: *const MobileNodeHandle) -> *mut c_char {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let node = unsafe { &*handle };
    let uri = node.engine.open_pairing_window().encode_uri();
    CString::new(uri)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Send files from mobile node to target `ip:port` (optional `fleet_spki_hex`). Returns JSON result.
///
/// # Safety
/// All non-null pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_send_files(
    handle: *const MobileNodeHandle,
    target_addr: *const c_char,
    fleet_spki_hex: *const c_char,
    paths_json: *const c_char,
) -> *mut c_char {
    if handle.is_null() || target_addr.is_null() || paths_json.is_null() {
        return std::ptr::null_mut();
    }
    let node = unsafe { &*handle };
    let Ok(addr_s) = unsafe { CStr::from_ptr(target_addr) }.to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(addr) = addr_s.parse::<SocketAddr>() else {
        return to_cstring(serde_json::json!({"ok": false, "error": "invalid address"}).to_string());
    };
    let pin = if fleet_spki_hex.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(fleet_spki_hex) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .and_then(|s| SpkiHash::from_hex(s).ok())
    };
    let Ok(paths_s) = unsafe { CStr::from_ptr(paths_json) }.to_str() else {
        return to_cstring(serde_json::json!({"ok": false, "error": "invalid utf8"}).to_string());
    };
    let Ok(paths) = serde_json::from_str::<Vec<String>>(paths_s) else {
        return to_cstring(serde_json::json!({"ok": false, "error": "invalid paths json"}).to_string());
    };
    let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();

    let res = node
        .runtime
        .block_on(node.engine.send_files(addr, pin, path_bufs, false));
    match res {
        Ok(r) => to_cstring(
            serde_json::json!({
                "ok": true,
                "transfer_id": hex::encode(r.ack.transfer_id),
                "committed": r.ack.committed_entries,
                "rejected": r.ack.rejected_total,
                "bytes_sent": r.bytes_sent,
            })
            .to_string(),
        ),
        Err(e) => to_cstring(serde_json::json!({"ok": false, "error": e.to_string()}).to_string()),
    }
}

/// Free a string returned by `nearlane_mobile_*`.
///
/// # Safety
/// `ptr` must have been returned by `nearlane_mobile_*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

fn to_cstring(s: String) -> *mut c_char {
    CString::new(s)
        .map(|c| c.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_extension_threshold_and_app_group_snapshot() {
        assert!(should_share_extension_direct_send(true, 10, 50 * 1024 * 1024));
        assert!(!should_share_extension_direct_send(false, 1, 100));
        assert!(!should_share_extension_direct_send(true, 201, 100));
        assert!(!should_share_extension_direct_send(
            true,
            1,
            SHARE_EXT_DIRECT_MAX_BYTES + 1
        ));
    }
}
