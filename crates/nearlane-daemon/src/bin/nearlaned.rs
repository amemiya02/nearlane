//! The background service. It owns everything, apps only show it.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::Parser;
use nearlane_core::{ApiError, Engine, EngineConfig, ErrorCode};
use nearlane_ipc::{Server, default_endpoint};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "nearlaned", version, about = "Background service of Nearlane")]
struct Args {
    /// Folder for the identity and state of this device
    #[arg(long, env = "NEARLANE_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// Socket or pipe for apps
    #[arg(long, env = "NEARLANE_IPC_SOCK")]
    ipc_path: Option<PathBuf>,
    /// Address to listen on for other devices
    #[arg(long, default_value = "0.0.0.0")]
    bind: IpAddr,
    /// UDP port. Another one is used if it is taken
    #[arg(long, default_value_t = 53318)]
    port: u16,
    /// Name of this device until the user picks another one
    #[arg(long)]
    device_name: Option<String>,
    /// Neither look for nearby devices nor be found
    #[arg(long)]
    no_mdns: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Whoever reads the log may be gone. Complaining about that to the same place would be a panic.
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).log_internal_errors(false).init();
    let args = Args::parse();

    let data_dir = args.data_dir.or_else(|| Some(dirs::data_local_dir()?.join("nearlane")));
    let downloads = dirs::download_dir().or_else(dirs::home_dir).context("there is no home folder")?;
    let name = args.device_name.unwrap_or_else(whoami::devicename);
    let config = EngineConfig {
        bind: SocketAddr::new(args.bind, args.port),
        discovery: !args.no_mdns,
        ..EngineConfig::new(data_dir.context("there is no data folder")?, name, downloads.join("Nearlane"))
    };
    // Bound first, so that a second instance ends before it touches anything.
    let server = Server::bind(&args.ipc_path.unwrap_or_else(default_endpoint))?;
    let engine = start(config).await?;
    // Before anyone gets an answer. Whoever got one may ask for the end at once.
    let stop = stop_requested()?;
    info!(port = engine.snapshot().this_device.port, "ready");
    tokio::select! {
        () = server.run(Arc::clone(&engine)) => {}
        () = stop => {}
    }
    info!("stopping");
    engine.shutdown().await;
    Ok(())
}

/// Start the engine, but let the last service finish. It may still be moving files to their place,
/// although it no longer listens.
async fn start(config: EngineConfig) -> Result<Arc<Engine>, ApiError> {
    let start = Instant::now();
    loop {
        match Engine::start(config.clone()).await {
            Err(err) if err.code == ErrorCode::AlreadyRunning && start.elapsed() < Duration::from_secs(70) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

/// Listens from now on, not only once it is awaited.
#[cfg(unix)]
fn stop_requested() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let (mut interrupt, mut terminate) = (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?);
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// Listens from now on, not only once it is awaited.
#[cfg(windows)]
fn stop_requested() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::windows::{ctrl_c, ctrl_close, ctrl_shutdown};
    let (mut interrupt, mut close, mut shutdown) = (ctrl_c()?, ctrl_close()?, ctrl_shutdown()?);
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = close.recv() => {}
            _ = shutdown.recv() => {}
        }
    })
}
