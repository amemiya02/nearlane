//! The engine inside a mobile app: start, stop, and the same JSON requests as everywhere else.

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use nearlane_core::{ApiError, Engine, EngineConfig, ErrorCode};
use serde::Deserialize;
use serde_json::json;
use tokio::runtime::Runtime;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().expect("threads can be started"));
static ENGINE: RwLock<Option<Arc<Engine>>> = RwLock::new(None);

#[derive(Deserialize)]
struct Config {
    data_dir: PathBuf,
    receive_dir: PathBuf,
    device_name: String,
}

fn start(config: &[u8]) -> Result<(), ApiError> {
    let config: Config =
        serde_json::from_slice(config).map_err(|err| ApiError::new(ErrorCode::InvalidRequest, err.to_string()))?;
    let mut engine = ENGINE.write().unwrap_or_else(PoisonError::into_inner);
    if engine.is_none() {
        let config = EngineConfig::new(config.data_dir, config.device_name, config.receive_dir);
        *engine = Some(RUNTIME.block_on(Engine::start(config))?);
    }
    Ok(())
}

fn call(request: &[u8]) -> Vec<u8> {
    // Not held during the call, which may take a while.
    let engine = ENGINE.read().unwrap_or_else(PoisonError::into_inner).clone();
    match engine {
        Some(engine) => RUNTIME.block_on(engine.call_json(request)),
        None => failure(ApiError::new(ErrorCode::NotRunning, "the engine was not started")),
    }
}

fn stop() {
    let mut engine = ENGINE.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(engine) = engine.take() {
        RUNTIME.block_on(engine.shutdown());
    }
}

fn failure(err: ApiError) -> Vec<u8> {
    json!({ "error": err }).to_string().into_bytes()
}

/// Panics must not reach the caller's language.
fn reply(answer: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    catch_unwind(AssertUnwindSafe(answer))
        .unwrap_or_else(|_| failure(ApiError::new(ErrorCode::Internal, "the engine crashed")))
}

fn start_reply(config: &[u8]) -> Vec<u8> {
    start(config).map_or_else(failure, |()| b"{\"ok\":null}".to_vec())
}

/// # Safety
/// `text` is null or a C string.
unsafe fn bytes<'a>(text: *const c_char) -> &'a [u8] {
    if text.is_null() { b"" } else { unsafe { CStr::from_ptr(text) }.to_bytes() }
}

fn into_c(text: Vec<u8>) -> *mut c_char {
    // JSON escapes null bytes.
    CString::new(text).unwrap_or_default().into_raw()
}

/// # Safety
/// `config` is null or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_start(config: *const c_char) -> *mut c_char {
    let config = unsafe { bytes(config) };
    into_c(reply(|| start_reply(config)))
}

/// # Safety
/// `request` is null or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_call(request: *const c_char) -> *mut c_char {
    let request = unsafe { bytes(request) };
    into_c(reply(|| call(request)))
}

#[unsafe(no_mangle)]
pub extern "C" fn nearlane_stop() {
    let _ = catch_unwind(stop);
}

/// # Safety
/// `string` is null or came from one of the functions above, and is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nearlane_free_string(string: *mut c_char) {
    if !string.is_null() {
        drop(unsafe { CString::from_raw(string) });
    }
}

#[cfg(target_os = "android")]
mod android {
    use jni::JNIEnv;
    use jni::objects::{JClass, JString};
    use jni::sys::jstring;

    use super::{call, reply, start_reply};

    fn answer(mut env: JNIEnv<'_>, text: JString<'_>, handle: fn(&[u8]) -> Vec<u8>) -> jstring {
        let text: String = env.get_string(&text).map(Into::into).unwrap_or_default();
        let answer = reply(|| handle(text.as_bytes()));
        env.new_string(String::from_utf8_lossy(&answer)).map_or(std::ptr::null_mut(), |answer| answer.into_raw())
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_nearlane_android_NativeEngine_start(
        env: JNIEnv<'_>,
        _: JClass<'_>,
        config: JString<'_>,
    ) -> jstring {
        answer(env, config, start_reply)
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_nearlane_android_NativeEngine_call(
        env: JNIEnv<'_>,
        _: JClass<'_>,
        request: JString<'_>,
    ) -> jstring {
        answer(env, request, call)
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_nearlane_android_NativeEngine_stop(_: JNIEnv<'_>, _: JClass<'_>) {
        super::nearlane_stop();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn talk(function: unsafe extern "C" fn(*const c_char) -> *mut c_char, text: &str) -> Value {
        let text = CString::new(text).unwrap();
        // SAFETY: `text` is a C string, and the reply is freed once.
        unsafe {
            let reply = function(text.as_ptr());
            let value = serde_json::from_slice(bytes(reply)).unwrap();
            nearlane_free_string(reply);
            value
        }
    }

    #[test]
    fn an_app_can_start_ask_and_stop() {
        assert_eq!(talk(nearlane_call, r#"{"method":"snapshot"}"#)["error"]["code"], "not_running");
        assert_eq!(talk(nearlane_start, "{}")["error"]["code"], "invalid_request");
        let home = tempfile::tempdir().unwrap();
        let config = json!({ "data_dir": home.path().join("data"), "receive_dir": home.path(), "device_name": "手机" });
        // Twice in a row, and again after a stop: apps get suspended and resumed.
        for _ in 0..2 {
            assert_eq!(talk(nearlane_start, &config.to_string()), json!({ "ok": null }));
            assert_eq!(talk(nearlane_start, &config.to_string()), json!({ "ok": null }));
            let snapshot = talk(nearlane_call, r#"{"method":"snapshot"}"#);
            assert_eq!(snapshot["ok"]["this_device"]["name"], "手机");
            nearlane_stop();
        }
        // SAFETY: null is allowed.
        assert_eq!(
            serde_json::from_slice::<Value>(unsafe { bytes(nearlane_call(std::ptr::null())) }).unwrap()["error"]["code"],
            "not_running"
        );
    }
}
