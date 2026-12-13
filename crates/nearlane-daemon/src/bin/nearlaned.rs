//! `nearlaned` — Background User-Session Daemon (§4.1).
//!
//! Sole owner of `redb` state store, discovery, QUIC transport, atomic staging/commit,
//! and local IPC server. Zero UI, zero public internet connections.

use std::net::IpAddr;
use std::path::PathBuf;

use clap::Parser;
use tracing::info;

#[derive(Parser)]
#[command(
    name = "nearlaned",
    version,
    about = "Nearlane background daemon (zero-account, offline LAN file transfer)"
)]
struct Args {
    /// Override data directory (holds identity key, redb state, logs)
    #[arg(long, env = "NEARLANE_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Override local IPC socket/pipe path
    #[arg(long, env = "NEARLANE_IPC_SOCK")]
    ipc_path: Option<PathBuf>,

    /// Local IP address to bind QUIC listener
    #[arg(long, default_value = "0.0.0.0")]
    bind: IpAddr,

    /// UDP QUIC port (default 53318; falls back to random port if busy)
    #[arg(long)]
    port: Option<u16>,

    /// Override human-readable device name
    #[arg(long)]
    device_name: Option<String>,

    /// Disable mDNS L1 responder/browser (useful for isolated loopback tests)
    #[arg(long, default_value_t = false)]
    no_mdns: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let daemon = nearlane_daemon::start_daemon(
        args.data_dir,
        args.ipc_path,
        args.bind,
        args.port,
        args.device_name,
        !args.no_mdns,
    )
    .await?;

    info!(
        device_id = %daemon.engine.device_id().short_display(),
        listen_addr = %daemon.engine.listen_addr,
        "nearlaned ready"
    );

    tokio::signal::ctrl_c().await?;
    info!("nearlaned shutting down cleanly");
    daemon.engine.endpoint.close(0u32.into(), b"shutdown");
    Ok(())
}
