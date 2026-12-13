//! Shared helpers for `nearlaned` daemon and `nearlane` CLI.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;

use nearlane_core::{EngineConfig, NearlaneEngine};
use nearlane_ipc::{IpcServer, default_ipc_endpoint};

pub struct RunningDaemon {
    pub engine: Arc<NearlaneEngine>,
    pub ipc: IpcServer,
}

/// Start `nearlaned` engine and local IPC server (reusable in integration tests!).
pub async fn start_daemon(
    data_dir: Option<PathBuf>,
    ipc_endpoint: Option<PathBuf>,
    bind_ip: IpAddr,
    listen_port: Option<u16>,
    device_name: Option<String>,
    enable_mdns: bool,
) -> anyhow::Result<RunningDaemon> {
    let mut cfg = EngineConfig::default_desktop();
    if let Some(d) = data_dir {
        cfg.data_dir = d;
    }
    cfg.bind_ip = bind_ip;
    cfg.listen_port = listen_port;
    cfg.device_name = device_name;
    cfg.enable_mdns = enable_mdns;
    // Allow zero reserve when running against custom test data dirs on small tmpfs if env requested
    if std::env::var("NEARLANE_TEST_ZERO_RESERVE").is_ok() {
        cfg.space_reserve_bytes = 0;
    }

    let engine = NearlaneEngine::start(cfg).await?;
    let ep = ipc_endpoint.unwrap_or_else(default_ipc_endpoint);
    let ipc = IpcServer::bind_and_spawn(ep, Arc::clone(&engine))?;

    Ok(RunningDaemon { engine, ipc })
}

pub fn default_bind_ip() -> IpAddr {
    IpAddr::V4(Ipv4Addr::UNSPECIFIED)
}
