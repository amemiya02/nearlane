//! The way to the engine, which runs in the background service `nearlaned`.

use std::sync::LazyLock;
use std::time::Duration;

use nearlane_core::{ApiError, ErrorCode, Request, Snapshot};
use nearlane_ipc::Client;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Notify;

use crate::service;

/// Waits for sockets and processes, so that the main thread only shows things.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("threads are available")
});

/// Run something off the main thread.
pub async fn background<T: Send + 'static>(
    work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    RUNTIME.spawn(work).await.unwrap_or_else(|err| Err(ApiError::new(ErrorCode::Internal, err.to_string())))
}

/// The state after `revision`, or the current one. `may_start` tells whether to start the engine if
/// it does not run.
pub async fn snapshot(revision: Option<u64>, may_start: bool) -> Result<Snapshot, ApiError> {
    #[cfg(debug_assertions)]
    if let Some(file) = recording::file() {
        return background(recording::snapshot(file, revision)).await;
    }
    background(async move {
        if revision.is_none() && may_start {
            service::ensure_running().await?;
        }
        Client::connect(service::endpoint()).await?.snapshot(revision).await
    })
    .await
}

pub async fn ask(request: Request) -> Result<(), ApiError> {
    #[cfg(debug_assertions)]
    if recording::file().is_some() {
        return Ok(());
    }
    background(async move { Client::connect(service::endpoint()).await?.call(&request).await.map(drop) }).await
}

/// Wait for a while. Returns true at once if somebody is impatient.
pub async fn pause(duration: Duration, impatient: &'static Notify) -> bool {
    let waiting = async move { Ok(tokio::time::timeout(duration, impatient.notified()).await.is_ok()) };
    background(waiting).await.unwrap_or(false)
}

/// Shows a snapshot from tests/ui-states instead of a running engine, and follows changes of the
/// file. `NEARLANE_DARK` changes the appearance, `NEARLANE_OPEN` opens "pairing" or "settings" or
/// makes the window "narrow".
#[cfg(debug_assertions)]
pub mod recording {
    use super::{ApiError, Duration, ErrorCode, Snapshot};

    pub fn file() -> Option<String> {
        std::env::var("NEARLANE_FIXTURE").ok()
    }

    pub async fn snapshot(file: String, revision: Option<u64>) -> Result<Snapshot, ApiError> {
        let changed = || std::fs::metadata(&file).and_then(|meta| meta.modified());
        let before = changed()?;
        while revision.is_some() && changed()? == before {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        serde_json::from_slice(&std::fs::read(&file)?)
            .map_err(|err| ApiError::new(ErrorCode::Internal, err.to_string()))
    }
}
