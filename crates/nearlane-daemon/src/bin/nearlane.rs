//! `nearlane` — Bilingual Command-Line Interface (`en` & `zh-Hans`, plus `--json`) (§4.1, §10.6).

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use fluent_bundle::FluentValue;
use nearlane_core::{Locale, Localizer, format_binary_bytes};
use nearlane_discovery::VisibilityMode;
use nearlane_ipc::{IpcClient, IpcRequest, IpcResponse, default_ipc_endpoint};

#[derive(Parser)]
#[command(
    name = "nearlane",
    version,
    about = "Nearlane CLI — zero-account offline near-field file transfer"
)]
struct Cli {
    /// Override UI language (`en` or `zh-Hans`); defaults to NEARLANE_LANG / LC_MESSAGES / LANG
    #[arg(long, global = true)]
    lang: Option<String>,

    /// Machine-readable unlocalized JSON output (§10.6 #5)
    #[arg(long, global = true, default_value_t = false)]
    json: bool,

    /// Override IPC socket path
    #[arg(long, global = true, env = "NEARLANE_IPC_SOCK")]
    ipc: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Command,
}

#[derive(Clone, ValueEnum)]
enum VisibilityArg {
    Everyone,
    FleetOnly,
    Stealth,
}

#[derive(Subcommand)]
enum Command {
    /// Show local daemon status, identity, and visibility mode
    Status,
    /// List nearby discovered devices
    Peers,
    /// Send files or folders to a peer
    Send {
        /// Target socket address (`ip:port`)
        #[arg(long)]
        to: String,
        /// Optional pinned Fleet peer SPKI hash (hex) for Fleet mode
        #[arg(long)]
        fleet_spki: Option<String>,
        /// Follow symlinks instead of skipping them
        #[arg(long, default_value_t = false)]
        follow_symlinks: bool,
        /// Local file or directory paths to send
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Send a text message without creating a file on receiver
    SendText {
        #[arg(long)]
        to: String,
        #[arg(long)]
        fleet_spki: Option<String>,
        text: String,
    },
    /// Device pairing (QR / 120s window)
    Pair {
        #[command(subcommand)]
        action: PairCmd,
    },
    /// Manage My Fleet devices
    Fleet {
        #[command(subcommand)]
        action: FleetCmd,
    },
    /// Inspect and respond to pending Nearby Guest transfer offers
    Guest {
        #[command(subcommand)]
        action: GuestCmd,
    },
    /// Inspect or cancel offline queued transfers
    Queue {
        #[command(subcommand)]
        action: QueueCmd,
    },
    /// Show recent transfer history
    History {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show active and recently finished/failed transfers with progress
    Transfers,
    /// Change discovery visibility mode
    Visibility { mode: VisibilityArg },
    /// Run Link Doctor diagnostics
    Doctor,
    /// Diagnostics export (`nearlane diag export <path>`)
    Diag {
        #[command(subcommand)]
        action: DiagCmd,
    },
}

#[derive(Subcommand)]
enum PairCmd {
    /// Open a 120-second pairing window and print QR URI
    Open,
    /// Close an open pairing window
    Close,
    /// Join a peer's Fleet using its scanned QR URI
    Join {
        qr_uri: String,
        #[arg(long)]
        addr: Option<String>,
    },
}

#[derive(Subcommand)]
enum FleetCmd {
    List,
    Revoke { spki_hex: String },
}

#[derive(Subcommand)]
enum GuestCmd {
    List,
    Accept { offer_id: String },
    Decline {
        offer_id: String,
        #[arg(long, default_value_t = false)]
        block: bool,
    },
}

#[derive(Subcommand)]
enum QueueCmd {
    List,
    Enqueue {
        #[arg(long)]
        spki: String,
        #[arg(long)]
        name: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    Cancel { queue_id: String },
}

#[derive(Subcommand)]
enum DiagCmd {
    /// Export an inspectable, local-only diagnostics bundle (§10.1)
    Export { output: PathBuf },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let locale = Locale::detect(cli.lang.as_deref());
    let l10n = Localizer::new(locale);
    let ep = cli.ipc.unwrap_or_else(default_ipc_endpoint);

    let req = match cli.cmd {
        Command::Status => IpcRequest::Status,
        Command::Peers => IpcRequest::ListPeers,
        Command::Send {
            to,
            fleet_spki,
            follow_symlinks,
            paths,
        } => {
            let abs_paths: Vec<String> = paths
                .into_iter()
                .map(|p| {
                    std::fs::canonicalize(&p)
                        .unwrap_or(p)
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            IpcRequest::SendFiles {
                target_addr: to,
                fleet_spki_hex: fleet_spki,
                paths: abs_paths,
                follow_symlinks,
            }
        }
        Command::SendText {
            to,
            fleet_spki,
            text,
        } => IpcRequest::SendText {
            target_addr: to,
            fleet_spki_hex: fleet_spki,
            text,
            is_clipboard: false,
        },
        Command::Pair { action } => match action {
            PairCmd::Open => IpcRequest::PairOpen,
            PairCmd::Close => IpcRequest::PairClose,
            PairCmd::Join { qr_uri, addr } => IpcRequest::PairJoinQr {
                qr_uri,
                override_addr: addr,
            },
        },
        Command::Fleet { action } => match action {
            FleetCmd::List => IpcRequest::FleetList,
            FleetCmd::Revoke { spki_hex } => IpcRequest::FleetRevoke { spki_hex },
        },
        Command::Guest { action } => match action {
            GuestCmd::List => IpcRequest::GuestList,
            GuestCmd::Accept { offer_id } => IpcRequest::GuestRespond {
                offer_id,
                accept: true,
                block_peer: false,
            },
            GuestCmd::Decline { offer_id, block } => IpcRequest::GuestRespond {
                offer_id,
                accept: false,
                block_peer: block,
            },
        },
        Command::Queue { action } => match action {
            QueueCmd::List => IpcRequest::QueueList,
            QueueCmd::Enqueue { spki, name, paths } => IpcRequest::EnqueueOffline {
                target_spki_hex: spki,
                target_device_name: name,
                paths: paths
                    .into_iter()
                    .map(|p| {
                        std::fs::canonicalize(&p)
                            .unwrap_or(p)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect(),
            },
            QueueCmd::Cancel { queue_id } => IpcRequest::QueueCancel { queue_id },
        },
        Command::History { limit } => IpcRequest::History { limit },
        Command::Transfers => IpcRequest::Transfers,
        Command::Visibility { mode } => IpcRequest::SetVisibility {
            mode: match mode {
                VisibilityArg::Everyone => VisibilityMode::Everyone,
                VisibilityArg::FleetOnly => VisibilityMode::FleetOnly,
                VisibilityArg::Stealth => VisibilityMode::Stealth,
            },
        },
        Command::Doctor => IpcRequest::LinkDoctor,
        Command::Diag { action } => match action {
            DiagCmd::Export { output } => IpcRequest::DiagExport {
                output_path: output.to_string_lossy().into_owned(),
            },
        },
    };

    let mut client = IpcClient::connect(&ep, "nearlane-cli").await?;
    let resp = client.call(&req).await?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    render_human(&l10n, resp)
}

fn render_human(l10n: &Localizer, resp: IpcResponse) -> Result<()> {
    match resp {
        IpcResponse::Ok => println!("OK"),
        IpcResponse::Error { code, message } => bail!("Error ({code}): {message}"),
        IpcResponse::Status(s) => {
            let vis_key = match s.visibility {
                VisibilityMode::Everyone => "visibility-everyone",
                VisibilityMode::FleetOnly => "visibility-fleet-only",
                VisibilityMode::Stealth => "visibility-stealth",
            };
            let key_key = if s.key_storage.is_hardware_backed() {
                "device-key-hardware"
            } else {
                "device-key-software-warning"
            };
            println!("{} v{}", l10n.tr("app-name", &[]), s.version);
            println!("  Device:     {} ({})", s.device_name, &s.device_id[..8]);
            println!("  SPKI Hash:  {}", s.spki_hash);
            println!("  Keystore:   {}", l10n.tr(key_key, &[]));
            println!("  QUIC Port:  UDP {}", s.listen_port);
            println!("  Visibility: {}", l10n.tr(vis_key, &[]));
            println!(
                "  {}: {} | Peers: {} | Guest Pending: {} | Queue: {}",
                l10n.tr("mode-fleet", &[]),
                s.fleet_count,
                s.discovered_count,
                s.pending_guest_count,
                s.offline_queue_count
            );
        }
        IpcResponse::Peers(peers) => {
            if peers.is_empty() {
                println!("{}", l10n.tr("doctor-no-peers", &[]));
            } else {
                for p in peers {
                    let badge = if p.is_fleet_hint {
                        l10n.tr("mode-fleet", &[])
                    } else {
                        l10n.tr("mode-guest", &[])
                    };
                    let name = p.device_name.as_deref().unwrap_or("<Fleet-Hidden>");
                    let addrs: Vec<String> = p.addresses.iter().map(|a| a.to_string()).collect();
                    println!("[{badge}] {name} — {}", addrs.join(", "));
                }
            }
        }
        IpcResponse::SendOutcome(o) => {
            let report = l10n.tr(
                "transfer-completed-report",
                &[
                    ("committed", FluentValue::from(o.committed_entries)),
                    ("rejected", FluentValue::from(o.rejected_total)),
                    ("skipped", FluentValue::from(o.skipped_local)),
                ],
            );
            let mbps = if o.elapsed_secs > 0.0 {
                (o.bytes_sent as f64) / o.elapsed_secs / (1024.0 * 1024.0)
            } else {
                0.0
            };
            println!(
                "{}: {report} ({}, {:.2} MiB/s)",
                l10n.tr("transfer-status-completed", &[]),
                format_binary_bytes(o.bytes_sent),
                mbps
            );
        }
        IpcResponse::PairingStarted(p) => {
            println!("{}", l10n.tr("pair-title", &[]));
            println!(
                "{}",
                l10n.tr("pair-qr-hint", &[("seconds", FluentValue::from(p.expires_in_secs))])
            );
            println!("QR URI: {}", p.qr_uri);
        }
        IpcResponse::FleetMember(m) => {
            println!(
                "{}: {}",
                l10n.tr("fleet-member-added-title", &[]),
                l10n.tr(
                    "fleet-member-added-body",
                    &[
                        ("device", FluentValue::from(m.device_name.as_str())),
                        (
                            "introducer",
                            FluentValue::from(m.introducer_spki_hash.device_id().short_display())
                        ),
                    ]
                )
            );
        }
        IpcResponse::FleetMembers(list) => {
            println!("{} ({}):", l10n.tr("mode-fleet", &[]), list.len());
            for m in list {
                println!("  {} — {}", m.device_name, m.spki_hash.to_hex());
            }
        }
        IpcResponse::GuestOffers(offers) => {
            for o in offers {
                println!(
                    "[{}] {}",
                    o.offer_id,
                    l10n.tr(
                        "guest-offer-title",
                        &[("peer", FluentValue::from(o.peer_name.as_str()))]
                    )
                );
                println!(
                    "  {}",
                    l10n.tr(
                        "guest-offer-body",
                        &[
                            ("count", FluentValue::from(o.total_entries)),
                            ("bytes", FluentValue::from(format_binary_bytes(o.total_bytes))),
                            ("code", FluentValue::from(o.sas_code.as_str())),
                        ]
                    )
                );
                if o.has_executable {
                    println!(
                        "  ! {}",
                        l10n.tr("guest-executable-warning", &[("ext", FluentValue::from("exec"))])
                    );
                }
            }
        }
        IpcResponse::QueueItems(items) => {
            for it in items {
                println!(
                    "[{}] -> {} ({} items, {:?})",
                    it.id,
                    it.target_device_name,
                    it.files.len(),
                    it.status
                );
            }
        }
        IpcResponse::History(hist) => {
            for h in hist {
                println!(
                    "[{}] {} {} ({}) — {} ({} items)",
                    h.status,
                    h.direction,
                    h.peer_name,
                    h.trust_mode,
                    format_binary_bytes(h.total_bytes),
                    h.committed_entries
                );
            }
        }
        IpcResponse::Doctor(doc) => {
            println!("=== {} ===", l10n.tr("doctor-title", &[]));
            println!("QUIC Port: UDP {}", doc.listen_port);
            println!("Eligible Interfaces: {}", doc.interfaces.len());
            for iface in &doc.interfaces {
                println!("  - {} ({:?}): {}", iface.name, iface.kind, iface.ip);
            }
            for issue in &doc.issues {
                let args: Vec<(&str, FluentValue<'_>)> = issue
                    .params
                    .iter()
                    .map(|(k, v)| (k.as_str(), FluentValue::from(v.as_str())))
                    .collect();
                println!("  * {}", l10n.tr(&issue.i18n_key, &args));
            }
        }
        IpcResponse::DiagExported { path } => {
            println!("{}: {path}", l10n.tr("action-export-diag", &[]));
        }
        IpcResponse::RecentTexts(items) => {
            if items.is_empty() {
                println!("(no received texts)");
            } else {
                for item in items {
                    println!("[{}] {} — {}", item.kind, item.peer_name, item.text);
                }
            }
        }
        IpcResponse::Transfers(items) => {
            if items.is_empty() {
                println!("(no active transfers)");
            } else {
                for t in items {
                    let pct = if t.total_bytes > 0 {
                        (t.bytes_transferred as f64 * 100.0 / t.total_bytes as f64).min(100.0)
                    } else if t.status == "completed" {
                        100.0
                    } else {
                        0.0
                    };
                    let err_suffix = t
                        .error_message
                        .as_deref()
                        .map(|e| format!(" | error: {e}"))
                        .unwrap_or_default();
                    println!(
                        "[{}][{}] {} — {:.1}% ({} / {}, {}/s){err_suffix}",
                        t.direction,
                        t.status,
                        t.peer_name,
                        pct,
                        format_binary_bytes(t.bytes_transferred),
                        format_binary_bytes(t.total_bytes),
                        format_binary_bytes(t.speed_bytes_per_sec)
                    );
                }
            }
        }
        IpcResponse::Subscribed => {}
    }
    Ok(())
}
