//! C ABI Client Exports for Swift (macOS), C++23 (Windows Agent/ShellExt), and C# 15 (WinUI 3) (§4.4).
//!
//! Ensures all non-Rust clients share the single Rust IPC framing & postcard codec implementation.

use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;

use crate::endpoint::default_ipc_endpoint;
use crate::protocol::{IpcRequest, IpcResponse};

/// Free a string returned by any `nearlane_ipc_*` C ABI function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_ipc_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

/// Return the default platform IPC endpoint path as a newly allocated UTF-8 C string.
/// Caller must free with `nearlane_ipc_free_string`.
#[unsafe(no_mangle)]
pub extern "C" fn nearlane_ipc_default_endpoint() -> *mut c_char {
    let ep = default_ipc_endpoint().to_string_lossy().into_owned();
    CString::new(ep)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Execute a single IPC RPC call specified as JSON (`IpcRequest`) against `endpoint_path`
/// (pass NULL or empty string to use the default platform endpoint).
///
/// Returns a newly allocated UTF-8 JSON string (`IpcResponse`) that caller must free via
/// `nearlane_ipc_free_string`. Never panics across FFI boundary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_ipc_call_json(
    endpoint_path: *const c_char,
    request_json: *const c_char,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| {
        if request_json.is_null() {
            return err_json(400, "request_json is null");
        }
        let req_str = match unsafe { CStr::from_ptr(request_json) }.to_str() {
            Ok(s) => s,
            Err(_) => return err_json(400, "invalid UTF-8 in request_json"),
        };
        let req: IpcRequest = match serde_json::from_str(req_str) {
            Ok(r) => r,
            Err(e) => return err_json(400, &format!("invalid request JSON: {e}")),
        };

        let ep: PathBuf = if endpoint_path.is_null() {
            default_ipc_endpoint()
        } else {
            match unsafe { CStr::from_ptr(endpoint_path) }.to_str() {
                Ok(s) if !s.is_empty() => PathBuf::from(s),
                _ => default_ipc_endpoint(),
            }
        };

        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => return err_json(500, &format!("runtime init failed: {e}")),
        };
        rt.block_on(async {
            match crate::client::IpcClient::connect(&ep, "nearlane-c-abi").await {
                Ok(mut cli) => match cli.call(&req).await {
                    Ok(resp) => serde_json::to_string(&resp)
                        .unwrap_or_else(|e| err_json(500, &e.to_string())),
                    Err(e) => err_json(500, &e.to_string()),
                },
                Err(e) => err_json(503, &format!("daemon unreachable: {e}")),
            }
        })
    });

    let json = result.unwrap_or_else(|_| err_json(500, "internal panic in nearlane_ipc_call_json"));
    CString::new(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn err_json(code: u16, msg: &str) -> String {
    serde_json::to_string(&IpcResponse::Error {
        code,
        message: msg.to_string(),
    })
    .unwrap_or_else(|_| format!(r#"{{"kind":"Error","data":{{"code":{code},"message":"error"}}}}"#))
}
