//! Starts the background service if nobody else did, and replaces one from another version.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use gtk::glib;
use nearlane_core::{ApiError, ErrorCode};
use nearlane_ipc::{Client, default_endpoint};
use tokio::net::UnixStream;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// A service that takes longer to start, stop or answer has a problem.
const PATIENCE: Duration = Duration::from_secs(10);

/// The service, if this app started it.
static STARTED: Mutex<Option<Child>> = Mutex::new(None);

pub fn endpoint() -> &'static Path {
    static ENDPOINT: LazyLock<PathBuf> = LazyLock::new(default_endpoint);
    &ENDPOINT
}

pub async fn ensure_running() -> Result<(), ApiError> {
    if is_current().await {
        return Ok(());
    }
    if UnixStream::connect(endpoint()).await.is_ok() {
        end_other().await?;
    }
    start().await
}

/// Whether a service of this version answers.
async fn is_current() -> bool {
    let Ok(mut client) = Client::connect(endpoint()).await else { return false };
    let answer = tokio::time::timeout(PATIENCE, client.snapshot(None)).await;
    matches!(answer, Ok(Ok(snapshot)) if snapshot.version == VERSION)
}

/// End the service if this app started it. The one of systemd stays.
pub fn stop() {
    let started = STARTED.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(mut service) = started
        && matches!(service.try_wait(), Ok(None))
    {
        terminate(service.id().cast_signed());
    }
}

async fn start() -> Result<(), ApiError> {
    // An earlier one that does not listen is of no use.
    stop();
    // The unit listens at the usual place only.
    let is_usual = std::env::var_os("NEARLANE_IPC_SOCK").is_none();
    if is_usual && control_unit("start").await && wait_until(true).await.is_ok() {
        if is_current().await {
            return Ok(());
        }
        // Another version is installed, and this app runs from somewhere else.
        control_unit("stop").await;
        wait_until(false).await?;
    }
    let failed = |err: std::io::Error| ApiError::new(ErrorCode::NotRunning, err.to_string());
    let folder = glib::user_cache_dir().join("nearlane");
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let log = folder.join("nearlaned.log");
    let mut command = Command::new(std::env::current_exe().map_err(failed)?.with_file_name("nearlaned"));
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).map_err(failed)?);
    let service = command.spawn().map_err(failed)?;
    STARTED.lock().unwrap_or_else(PoisonError::into_inner).replace(service);
    wait_until(true).await?;
    // It listens before it reads its data, and ends if it cannot.
    if !is_current().await {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if has_ended() {
        let log = String::from_utf8_lossy(&std::fs::read(&log).map_err(failed)?).into_owned();
        return Err(ApiError::new(ErrorCode::NotRunning, last_words(&log)));
    }
    Ok(())
}

/// Whether the service that this app started is gone again.
fn has_ended() -> bool {
    let mut started = STARTED.lock().unwrap_or_else(PoisonError::into_inner);
    started.as_mut().is_some_and(|service| !matches!(service.try_wait(), Ok(None)))
}

/// Why the service ended, as it prints it: “Error: …”, then a list of causes.
fn last_words(log: &str) -> String {
    let report = log.rsplit_once("Error: ").map_or("the service ended", |(_, report)| report);
    let lines = report.lines().map(str::trim).filter(|line| !line.is_empty() && *line != "Caused by:");
    lines.collect::<Vec<_>>().join(" · ")
}

/// Whether systemd knows the service and could start or stop it.
async fn control_unit(verb: &str) -> bool {
    let mut command = tokio::process::Command::new("systemctl");
    command.args(["--user", verb, "nearlaned.service"]).stdout(Stdio::null()).stderr(Stdio::null());
    command.status().await.is_ok_and(|status| status.success())
}

/// End a service that speaks another language or belongs to another version.
async fn end_other() -> Result<(), ApiError> {
    let owner = UnixStream::connect(endpoint()).await?.peer_cred()?.pid();
    // 0 stands for a process outside of this sandbox, but for `kill` it is this app itself.
    let owner = owner.filter(|pid| *pid > 1);
    terminate(owner.ok_or_else(|| ApiError::new(ErrorCode::VersionMismatch, "cannot replace the other service"))?);
    wait_until(false).await
}

fn terminate(pid: libc::pid_t) {
    // SAFETY: has no preconditions. The process stops by itself, and a wrong id only fails.
    unsafe { libc::kill(pid, libc::SIGTERM) };
}

/// Wait until somebody listens or nobody does any more. Ends early if there is nothing to wait for.
async fn wait_until(listens: bool) -> Result<(), ApiError> {
    let reached = async {
        while UnixStream::connect(endpoint()).await.is_ok() != listens && !(listens && has_ended()) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let late = |_| ApiError::new(ErrorCode::NotRunning, "the service takes too long");
    tokio::time::timeout(PATIENCE, reached).await.map_err(late)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_reason_for_a_failed_start_is_found_in_the_log() {
        let log = "INFO starting\nError: cannot read the identity\n\nCaused by:\n    Permission denied\n";
        assert_eq!(super::last_words(log), "cannot read the identity · Permission denied");
        assert_eq!(super::last_words("INFO starting\n"), "the service ended");
    }
}
