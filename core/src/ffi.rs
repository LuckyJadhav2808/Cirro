//! C ABI used by the Flutter app: JSON in, JSON out.
use crate::api::{App, envelope};
use crate::{Error, Result, crypto};
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char};
use std::sync::{Arc, OnceLock};
use tokio::runtime::Runtime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static APP: tokio::sync::Mutex<Option<Arc<App>>> = tokio::sync::Mutex::const_new(None);

async fn handle(request: &str) -> Result<Value> {
    let p: Value = serde_json::from_str(request)?;
    if p["cmd"] == "init" {
        let key: [u8; 32] = crypto::unhex(p["deviceKey"].as_str().unwrap_or(""))?
            .try_into()
            .map_err(|_| Error::Invalid("device key must be 32 bytes".into()))?;
        let dir = p["dataDir"]
            .as_str()
            .ok_or_else(|| Error::Invalid("missing dataDir".into()))?;
        let mut app = APP.lock().await;
        if app.is_none() {
            *app = Some(App::init(dir.into(), key).await?);
        }
        return Ok(Value::Null);
    }
    let app = APP
        .lock()
        .await
        .clone()
        .ok_or_else(|| Error::Invalid("not initialised".into()))?;
    app.call(&p).await
}

/// # Safety
/// `request` must be a valid NUL-terminated string. Free the result with
/// `stowage_free`. Blocks the calling thread; call it off the UI thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stowage_call(request: *const c_char) -> *mut c_char {
    // SAFETY: the caller guarantees a valid C string.
    let request = unsafe { CStr::from_ptr(request) }
        .to_string_lossy()
        .into_owned();
    let response = std::panic::catch_unwind(|| {
        let runtime = RUNTIME.get_or_init(|| Runtime::new().expect("cannot start async runtime"));
        envelope(runtime.block_on(handle(&request)))
    })
    .unwrap_or_else(
        |_| json!({"error": {"code": "internal", "message": "The core stopped unexpectedly"}}),
    );
    CString::new(response.to_string())
        .unwrap_or_default()
        .into_raw()
}

/// # Safety
/// `response` must come from `stowage_call` and be freed only once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stowage_free(response: *mut c_char) {
    if !response.is_null() {
        // SAFETY: the pointer was produced by CString::into_raw above.
        drop(unsafe { CString::from_raw(response) });
    }
}
