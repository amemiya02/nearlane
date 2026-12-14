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
        // Try default UDP 53318 first (auto-falls back to ephemeral if busy)
        listen_port: None,
        device_name: name,
        enable_mdns,
        // §5.3: Mobile does NOT keep idle connections alive
        enable_keepalive: false,
        space_reserve_bytes: 32 * 1024 * 1024,
    };

    match runtime.block_on(NearlaneEngine::start(cfg)) {
        Ok(engine) => Box::into_raw(Box::new(MobileNodeHandle { runtime, engine })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Start an embedded mobile `NearlaneEngine` with an explicit user-visible `receive_dir`
/// (e.g. iOS `Documents/Nearlane` exposed in the Files app).
///
/// # Safety
/// All non-null pointers must be valid null-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_start_with_dirs(
    data_dir: *const c_char,
    receive_dir: *const c_char,
    device_name: *const c_char,
    enable_mdns: bool,
) -> *mut MobileNodeHandle {
    if data_dir.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(dir_str) = unsafe { CStr::from_ptr(data_dir) }.to_str() else {
        return std::ptr::null_mut();
    };
    let recv_str = if receive_dir.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(receive_dir) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let name = if device_name.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(device_name) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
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
        listen_port: None,
        device_name: name,
        enable_mdns,
        enable_keepalive: false,
        space_reserve_bytes: 32 * 1024 * 1024,
    };

    match runtime.block_on(NearlaneEngine::start(cfg)) {
        Ok(engine) => {
            let target_recv = recv_str
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(dir_str).join("received"));
            let _ = engine.set_default_receive_dir(target_recv);
            Box::into_raw(Box::new(MobileNodeHandle { runtime, engine }))
        }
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
        return to_cstring(r#"{"running":false}"#.to_string());
    }
    let node = unsafe { &*handle };
    let settings = node.engine.settings.read().clone();
    let doctor = node.engine.link_doctor_report();
    let receive_dir = node
        .engine
        .policy
        .read()
        .default_root
        .to_string_lossy()
        .into_owned();
    let history = node.engine.store.list_history(20).unwrap_or_default();
    let val = serde_json::json!({
        "running": true,
        "version": env!("CARGO_PKG_VERSION"),
        "device_name": settings.device_name,
        "device_id": node.engine.device_id().to_hex(),
        "spki_hash": node.engine.spki_hash().to_hex(),
        "listen_port": node.engine.listen_addr.port(),
        "visibility": settings.visibility,
        "receive_dir": receive_dir,
        "fleet_count": node.engine.fleet_members().len(),
        "fleet_members": node.engine.fleet_members(),
        "peers": node.engine.discovered_peers(),
        "pending_guest_offers": node.engine.pending_guest_offers(),
        "recent_texts": node.engine.recent_texts(),
        "transfers": node.engine.active_transfers(),
        "interfaces": doctor.interfaces,
        "history": history,
    });
    CString::new(val.to_string())
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Update visibility mode (`"Everyone"`, `"FleetOnly"`, `"Stealth"`).
///
/// # Safety
/// `handle` and `mode` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_set_visibility(
    handle: *const MobileNodeHandle,
    mode: *const c_char,
) -> bool {
    if handle.is_null() || mode.is_null() {
        return false;
    }
    let node = unsafe { &*handle };
    let Ok(mode_str) = unsafe { CStr::from_ptr(mode) }.to_str() else {
        return false;
    };
    let parsed = match mode_str {
        "Everyone" => nearlane_discovery::VisibilityMode::Everyone,
        "FleetOnly" => nearlane_discovery::VisibilityMode::FleetOnly,
        "Stealth" => nearlane_discovery::VisibilityMode::Stealth,
        _ => return false,
    };
    node.engine.set_visibility(parsed).is_ok()
}

/// Accept or decline a pending Guest transfer offer (6-digit SAS verification).
///
/// # Safety
/// `handle` and `offer_id` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_guest_respond(
    handle: *const MobileNodeHandle,
    offer_id: *const c_char,
    accept: bool,
    block_peer: bool,
) -> bool {
    if handle.is_null() || offer_id.is_null() {
        return false;
    }
    let node = unsafe { &*handle };
    let Ok(oid) = unsafe { CStr::from_ptr(offer_id) }.to_str() else {
        return false;
    };
    node.engine.respond_guest_offer(oid, accept, block_peer).is_ok()
}

/// Join a Fleet device using a `nearlane://pair?...` QR URI. Free result with `nearlane_mobile_free_string`.
///
/// # Safety
/// All non-null pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_pair_join(
    handle: *const MobileNodeHandle,
    qr_uri: *const c_char,
    override_addr: *const c_char,
) -> *mut c_char {
    if handle.is_null() || qr_uri.is_null() {
        return to_cstring(r#"{"ok":false,"error":"invalid arguments"}"#.to_string());
    }
    let node = unsafe { &*handle };
    let Ok(uri) = unsafe { CStr::from_ptr(qr_uri) }.to_str() else {
        return to_cstring(r#"{"ok":false,"error":"invalid utf8"}"#.to_string());
    };
    let ov = if override_addr.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(override_addr) }
            .to_str()
            .ok()
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| s.trim().parse::<SocketAddr>().ok())
    };
    match node.runtime.block_on(node.engine.pair_via_qr(uri, ov)) {
        Ok(member) => to_cstring(
            serde_json::json!({
                "ok": true,
                "device_name": member.device_name,
                "spki_hash": member.spki_hash.to_hex(),
            })
            .to_string(),
        ),
        Err(e) => to_cstring(serde_json::json!({"ok": false, "error": e.to_string()}).to_string()),
    }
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

/// Request interactive 6-digit SAS pairing directly to a nearby peer `ip:port` to mark it as My Fleet.
/// Free result with `nearlane_mobile_free_string`.
///
/// # Safety
/// All non-null pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_pair_request(
    handle: *const MobileNodeHandle,
    target_addr: *const c_char,
) -> *mut c_char {
    if handle.is_null() || target_addr.is_null() {
        return to_cstring(r#"{"ok":false,"error":"invalid arguments"}"#.to_string());
    }
    let node = unsafe { &*handle };
    let Ok(addr_s) = unsafe { CStr::from_ptr(target_addr) }.to_str() else {
        return to_cstring(r#"{"ok":false,"error":"invalid utf8"}"#.to_string());
    };
    let Ok(addr) = addr_s.trim().parse::<SocketAddr>() else {
        return to_cstring(r#"{"ok":false,"error":"invalid address"}"#.to_string());
    };
    match node.runtime.block_on(node.engine.request_sas_pairing(addr)) {
        Ok(member) => to_cstring(
            serde_json::json!({
                "ok": true,
                "device_name": member.device_name,
                "spki_hash": member.spki_hash.to_hex(),
            })
            .to_string(),
        ),
        Err(e) => to_cstring(serde_json::json!({"ok": false, "error": e.to_string()}).to_string()),
    }
}

/// Revoke a paired Fleet member by its SPKI hex hash. Free result with `nearlane_mobile_free_string`.
///
/// # Safety
/// All non-null pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_fleet_revoke(
    handle: *const MobileNodeHandle,
    spki_hex: *const c_char,
) -> *mut c_char {
    if handle.is_null() || spki_hex.is_null() {
        return to_cstring(r#"{"ok":false,"error":"invalid arguments"}"#.to_string());
    }
    let node = unsafe { &*handle };
    let Ok(hex_s) = unsafe { CStr::from_ptr(spki_hex) }.to_str() else {
        return to_cstring(r#"{"ok":false,"error":"invalid utf8"}"#.to_string());
    };
    let Ok(spki) = SpkiHash::from_hex(hex_s.trim()) else {
        return to_cstring(r#"{"ok":false,"error":"invalid spki hash"}"#.to_string());
    };
    match node.engine.revoke_fleet_member(spki) {
        Ok(()) => to_cstring(r#"{"ok":true}"#.to_string()),
        Err(e) => to_cstring(serde_json::json!({"ok": false, "error": e.to_string()}).to_string()),
    }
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

/// Send text or clipboard snippet from mobile node to target `ip:port`. Returns JSON result.
///
/// # Safety
/// All non-null pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_send_text(
    handle: *const MobileNodeHandle,
    target_addr: *const c_char,
    fleet_spki_hex: *const c_char,
    text: *const c_char,
    is_clipboard: bool,
) -> *mut c_char {
    if handle.is_null() || target_addr.is_null() || text.is_null() {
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
    let Ok(body) = unsafe { CStr::from_ptr(text) }.to_str() else {
        return to_cstring(serde_json::json!({"ok": false, "error": "invalid utf8"}).to_string());
    };

    let res = node
        .runtime
        .block_on(node.engine.send_text(addr, pin, body.to_string(), is_clipboard));
    match res {
        Ok(r) => to_cstring(
            serde_json::json!({
                "ok": true,
                "bytes_sent": r.bytes_sent,
            })
            .to_string(),
        ),
        Err(e) => to_cstring(serde_json::json!({"ok": false, "error": e.to_string()}).to_string()),
    }
}

/// Dismiss a received text/clipboard snippet from the mobile in-memory inbox.
///
/// # Safety
/// `handle` and `transfer_id_hex` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_dismiss_text(
    handle: *const MobileNodeHandle,
    transfer_id_hex: *const c_char,
) {
    if handle.is_null() || transfer_id_hex.is_null() {
        return;
    }
    let node = unsafe { &*handle };
    if let Ok(tid) = unsafe { CStr::from_ptr(transfer_id_hex) }.to_str() {
        node.engine.dismiss_text(tid);
    }
}

/// Dismiss a finished or failed transfer banner from the live progress list.
///
/// # Safety
/// `handle` and `transfer_id_hex` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_mobile_dismiss_transfer(
    handle: *const MobileNodeHandle,
    transfer_id_hex: *const c_char,
) {
    if handle.is_null() || transfer_id_hex.is_null() {
        return;
    }
    let node = unsafe { &*handle };
    if let Ok(tid) = unsafe { CStr::from_ptr(transfer_id_hex) }.to_str() {
        node.engine.dismiss_transfer(tid);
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

// ---------------------------------------------------------------------------
// Android JNI Bindings for `app.nearlane.android.NearlaneFfiBridge`
// Compiled on all targets so desktop CI type-checks every JNI entry point.
// ---------------------------------------------------------------------------
pub mod android_jni {
    use super::*;
    use jni::JNIEnv;
    use jni::objects::{JClass, JString};
    use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jlong, jstring};
    use nearlane_discovery::VisibilityMode;

    fn jstr_opt(env: &mut JNIEnv, s: &JString) -> Option<String> {
        if s.is_null() {
            return None;
        }
        env.get_string(s).ok().map(Into::into)
    }

    fn return_jstr(env: &JNIEnv, val: &str) -> jstring {
        env.new_string(val)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeStart(
        mut env: JNIEnv,
        _class: JClass,
        data_dir: JString,
        receive_dir: JString,
        device_name: JString,
        enable_mdns: jboolean,
    ) -> jlong {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(data_path) = jstr_opt(&mut env, &data_dir) else {
                return 0;
            };
            let recv_path = jstr_opt(&mut env, &receive_dir).filter(|s| !s.is_empty());
            let name = jstr_opt(&mut env, &device_name).filter(|s| !s.is_empty());

            let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                return 0;
            };

            let cfg = EngineConfig {
                data_dir: PathBuf::from(&data_path),
                bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                listen_port: None,
                device_name: name,
                enable_mdns: enable_mdns != 0,
                enable_keepalive: false,
                space_reserve_bytes: 32 * 1024 * 1024,
            };

            match runtime.block_on(NearlaneEngine::start(cfg)) {
                Ok(engine) => {
                    let target_recv = recv_path
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from(&data_path).join("received"));
                    let _ = engine.set_default_receive_dir(target_recv);
                    Box::into_raw(Box::new(MobileNodeHandle { runtime, engine })) as jlong
                }
                Err(_) => 0,
            }
        }));
        res.unwrap_or(0)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeStop(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) {
        if handle != 0 {
            let _ = std::panic::catch_unwind(|| unsafe {
                nearlane_mobile_stop(handle as *mut MobileNodeHandle);
            });
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeStatusJson(
        env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"running":false}"#);
        }
        let json = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            let settings = node.engine.settings.read().clone();
            let doctor = node.engine.link_doctor_report();
            let receive_dir = node.engine.policy.read().default_root.to_string_lossy().into_owned();
            let history = node.engine.store.list_history(20).unwrap_or_default();
            serde_json::json!({
                "running": true,
                "version": env!("CARGO_PKG_VERSION"),
                "device_name": settings.device_name,
                "device_id": node.engine.device_id().to_hex(),
                "spki_hash": node.engine.spki_hash().to_hex(),
                "listen_port": node.engine.listen_addr.port(),
                "visibility": settings.visibility,
                "receive_dir": receive_dir,
                "fleet_count": node.engine.fleet_members().len(),
                "fleet_members": node.engine.fleet_members(),
                "peers": node.engine.discovered_peers(),
                "pending_guest_offers": node.engine.pending_guest_offers(),
                "recent_texts": node.engine.recent_texts(),
                "transfers": node.engine.active_transfers(),
                "interfaces": doctor.interfaces,
                "history": history,
            })
            .to_string()
        })
        .unwrap_or_else(|_| r#"{"running":false}"#.to_string());
        return_jstr(&env, &json)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeSetVisibility(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        mode: JString,
    ) -> jboolean {
        if handle == 0 {
            return JNI_FALSE;
        }
        let Some(mode_str) = jstr_opt(&mut env, &mode) else {
            return JNI_FALSE;
        };
        let parsed = match mode_str.as_str() {
            "Everyone" => VisibilityMode::Everyone,
            "FleetOnly" => VisibilityMode::FleetOnly,
            "Stealth" => VisibilityMode::Stealth,
            _ => return JNI_FALSE,
        };
        let ok = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            node.engine.set_visibility(parsed).is_ok()
        })
        .unwrap_or(false);
        if ok { JNI_TRUE } else { JNI_FALSE }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativePairOpen(
        env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, "");
        }
        let uri = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            node.engine.open_pairing_window().encode_uri()
        })
        .unwrap_or_default();
        return_jstr(&env, &uri)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativePairJoin(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        qr_uri: JString,
        override_addr: JString,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"ok":false,"error":"engine not running"}"#);
        }
        let Some(uri) = jstr_opt(&mut env, &qr_uri) else {
            return return_jstr(&env, r#"{"ok":false,"error":"empty uri"}"#);
        };
        let ov = jstr_opt(&mut env, &override_addr)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| s.trim().parse::<SocketAddr>().ok());
        let out = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            match node.runtime.block_on(node.engine.pair_via_qr(&uri, ov)) {
                Ok(m) => serde_json::json!({
                    "ok": true,
                    "device_name": m.device_name,
                    "spki_hash": m.spki_hash.to_hex(),
                })
                .to_string(),
                Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}).to_string(),
            }
        })
        .unwrap_or_else(|_| r#"{"ok":false,"error":"panic"}"#.to_string());
        return_jstr(&env, &out)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativePairRequest(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        target_addr: JString,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"ok":false,"error":"engine not running"}"#);
        }
        let Some(addr_s) = jstr_opt(&mut env, &target_addr) else {
            return return_jstr(&env, r#"{"ok":false,"error":"missing address"}"#);
        };
        let Ok(addr) = addr_s.trim().parse::<SocketAddr>() else {
            return return_jstr(&env, r#"{"ok":false,"error":"invalid address"}"#);
        };
        let out = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            match node.runtime.block_on(node.engine.request_sas_pairing(addr)) {
                Ok(m) => serde_json::json!({
                    "ok": true,
                    "device_name": m.device_name,
                    "spki_hash": m.spki_hash.to_hex(),
                })
                .to_string(),
                Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}).to_string(),
            }
        })
        .unwrap_or_else(|_| r#"{"ok":false,"error":"panic"}"#.to_string());
        return_jstr(&env, &out)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeFleetRevoke(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        spki_hex: JString,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"ok":false,"error":"engine not running"}"#);
        }
        let Some(hex_s) = jstr_opt(&mut env, &spki_hex) else {
            return return_jstr(&env, r#"{"ok":false,"error":"missing spki"}"#);
        };
        let Ok(spki) = SpkiHash::from_hex(hex_s.trim()) else {
            return return_jstr(&env, r#"{"ok":false,"error":"invalid spki"}"#);
        };
        let out = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            match node.engine.revoke_fleet_member(spki) {
                Ok(()) => r#"{"ok":true}"#.to_string(),
                Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}).to_string(),
            }
        })
        .unwrap_or_else(|_| r#"{"ok":false,"error":"panic"}"#.to_string());
        return_jstr(&env, &out)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeGuestRespond(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        offer_id: JString,
        accept: jboolean,
        block_peer: jboolean,
    ) -> jboolean {
        if handle == 0 {
            return JNI_FALSE;
        }
        let Some(oid) = jstr_opt(&mut env, &offer_id) else {
            return JNI_FALSE;
        };
        let ok = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            node.engine
                .respond_guest_offer(&oid, accept != 0, block_peer != 0)
                .is_ok()
        })
        .unwrap_or(false);
        if ok { JNI_TRUE } else { JNI_FALSE }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeSendFiles(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        target_addr: JString,
        fleet_spki_hex: JString,
        paths_json: JString,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"ok":false,"error":"engine not running"}"#);
        }
        let Some(addr_s) = jstr_opt(&mut env, &target_addr) else {
            return return_jstr(&env, r#"{"ok":false,"error":"missing target_addr"}"#);
        };
        let Ok(addr) = addr_s.trim().parse::<SocketAddr>() else {
            return return_jstr(&env, r#"{"ok":false,"error":"invalid target address"}"#);
        };
        let pin = jstr_opt(&mut env, &fleet_spki_hex)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| SpkiHash::from_hex(s.trim()).ok());
        let Some(paths_s) = jstr_opt(&mut env, &paths_json) else {
            return return_jstr(&env, r#"{"ok":false,"error":"missing paths"}"#);
        };
        let Ok(paths) = serde_json::from_str::<Vec<String>>(&paths_s) else {
            return return_jstr(&env, r#"{"ok":false,"error":"invalid paths json"}"#);
        };
        let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let out = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            match node
                .runtime
                .block_on(node.engine.send_files(addr, pin, path_bufs, false))
            {
                Ok(r) => serde_json::json!({
                    "ok": true,
                    "committed": r.ack.committed_entries,
                    "rejected": r.ack.rejected_total,
                    "bytes_sent": r.bytes_sent,
                })
                .to_string(),
                Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}).to_string(),
            }
        })
        .unwrap_or_else(|_| r#"{"ok":false,"error":"panic"}"#.to_string());
        return_jstr(&env, &out)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeSendText(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        target_addr: JString,
        fleet_spki_hex: JString,
        text: JString,
        is_clipboard: jboolean,
    ) -> jstring {
        if handle == 0 {
            return return_jstr(&env, r#"{"ok":false,"error":"engine not running"}"#);
        }
        let Some(addr_s) = jstr_opt(&mut env, &target_addr) else {
            return return_jstr(&env, r#"{"ok":false,"error":"missing target_addr"}"#);
        };
        let Ok(addr) = addr_s.trim().parse::<SocketAddr>() else {
            return return_jstr(&env, r#"{"ok":false,"error":"invalid target address"}"#);
        };
        let pin = jstr_opt(&mut env, &fleet_spki_hex)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| SpkiHash::from_hex(s.trim()).ok());
        let Some(body) = jstr_opt(&mut env, &text) else {
            return return_jstr(&env, r#"{"ok":false,"error":"empty text"}"#);
        };
        let out = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            match node
                .runtime
                .block_on(node.engine.send_text(addr, pin, body, is_clipboard != 0))
            {
                Ok(r) => serde_json::json!({
                    "ok": true,
                    "bytes_sent": r.bytes_sent,
                })
                .to_string(),
                Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}).to_string(),
            }
        })
        .unwrap_or_else(|_| r#"{"ok":false,"error":"panic"}"#.to_string());
        return_jstr(&env, &out)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeDismissText(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        transfer_id_hex: JString,
    ) {
        if handle == 0 {
            return;
        }
        let Some(tid) = jstr_opt(&mut env, &transfer_id_hex) else {
            return;
        };
        let _ = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            node.engine.dismiss_text(&tid);
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_app_nearlane_android_NearlaneFfiBridge_nativeDismissTransfer(
        mut env: JNIEnv,
        _class: JClass,
        handle: jlong,
        transfer_id_hex: JString,
    ) {
        if handle == 0 {
            return;
        }
        let Some(tid) = jstr_opt(&mut env, &transfer_id_hex) else {
            return;
        };
        let _ = std::panic::catch_unwind(|| {
            let node = unsafe { &*(handle as *const MobileNodeHandle) };
            node.engine.dismiss_transfer(&tid);
        });
    }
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
