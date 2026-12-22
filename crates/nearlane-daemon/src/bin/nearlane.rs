//! The command line.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use nearlane_core::{ApiError, Device, ErrorCode, PairingStatus, Request, Snapshot, Status, Transfer, Visibility};
use nearlane_ipc::{Client, Words, default_endpoint, format_bytes};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "nearlane", version, about = "Send files and messages to nearby devices")]
struct Cli {
    /// Language of the output: en or zh-Hans
    #[arg(long, global = true)]
    lang: Option<String>,
    /// Print JSON with stable names instead of text
    #[arg(long, global = true)]
    json: bool,
    /// Socket or pipe of the background service
    #[arg(long, global = true, env = "NEARLANE_IPC_SOCK")]
    ipc: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

/// Names of commands up to version 0.1.4 keep working.
#[derive(Subcommand)]
enum Command {
    /// Show this device and what keeps it from finding others
    #[command(alias = "doctor")]
    Status,
    /// List your own devices and those nearby
    #[command(alias = "peers")]
    Devices,
    /// Send files and folders
    Send {
        /// Name, id or address of the device
        #[arg(long)]
        to: String,
        /// Send what links inside of folders point to instead of skipping them
        #[arg(long)]
        follow_symlinks: bool,
        /// Do not wait for the end. Files for your own devices are sent once those are back
        #[arg(long)]
        detach: bool,
        #[arg(long, hide = true)]
        fleet_spki: Option<String>,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Send a message. Without TEXT, it is read from the standard input
    SendText {
        /// Name, id or address of the device
        #[arg(long)]
        to: String,
        #[arg(long, hide = true)]
        fleet_spki: Option<String>,
        text: Option<String>,
    },
    /// List what is being sent and received, and what was
    #[command(alias = "history")]
    Transfers {
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Stop a transfer
    Cancel { id: String },
    /// Repeat a transfer that failed or was cancelled
    Retry { id: String },
    /// Forget all transfers that are over
    Clear,
    /// List what waits for your decision
    Requests,
    /// Accept a request
    Accept { id: String },
    /// Turn down a request
    Decline {
        id: String,
        /// Also turn down everything else from this device
        #[arg(long)]
        block: bool,
    },
    /// Make another device one of your own
    #[command(subcommand)]
    Pair(Pair),
    /// Make one of your devices a stranger again
    Remove { device: String },
    /// Change the name of this device
    Rename { name: String },
    /// Change who can find this device
    Visibility { mode: Mode },
    /// Change where received files are stored
    Folder { path: PathBuf },
    /// Write a report for developers, without names or contents
    Report { path: PathBuf },

    #[command(subcommand, hide = true)]
    Fleet(Fleet),
    #[command(subcommand, hide = true)]
    Guest(Guest),
    #[command(subcommand, hide = true)]
    Queue(Queue),
    #[command(subcommand, hide = true)]
    Diag(Diag),
}

#[derive(Subcommand)]
enum Pair {
    /// Show a code and a link for the other device
    Open,
    /// Use the link from the other device
    Join { link: String },
    /// Compare a code with a nearby device
    Request { device: String },
    /// Stop pairing
    #[command(alias = "close")]
    Cancel,
}

#[derive(Subcommand)]
enum Fleet {
    List,
    Revoke { device: String },
}

#[derive(Subcommand)]
enum Guest {
    List,
    Accept {
        id: String,
    },
    Decline {
        id: String,
        #[arg(long)]
        block: bool,
    },
}

#[derive(Subcommand)]
enum Queue {
    List,
    Cancel { id: String },
}

#[derive(Subcommand)]
enum Diag {
    Export { path: PathBuf },
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Everyone,
    /// Only your own devices
    FleetOnly,
    /// Nobody. You can still send
    Stealth,
}

type Result<T> = std::result::Result<T, ApiError>;

/// Text goes to people, JSON to programs.
struct Output {
    words: Words,
    json: bool,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let out = Output { words: Words::detect(cli.lang.as_deref()), json: cli.json };
    let endpoint = cli.ipc.unwrap_or_else(default_endpoint);
    match run(cli.command, &endpoint, &out).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            if out.json {
                println!("{}", json!({ "error": err }));
            } else {
                eprintln!("{} ({})", out.words.error(err.code), printable(&err.detail));
            }
            ExitCode::FAILURE
        }
    }
}

/// Whether what was asked for has happened.
async fn run(command: Command, endpoint: &Path, out: &Output) -> Result<bool> {
    let mut client = Client::connect(endpoint).await?;
    let snapshot = client.snapshot(None).await?;
    let request = match command {
        Command::Status => return Ok(out.status(&snapshot)),
        Command::Devices => return Ok(out.devices(&snapshot.devices)),
        Command::Fleet(Fleet::List) => {
            let own: Vec<_> = snapshot.devices.into_iter().filter(|device| device.trusted).collect();
            return Ok(out.devices(&own));
        }
        Command::Transfers { limit } => {
            let count = limit.unwrap_or(usize::MAX).min(snapshot.transfers.len());
            return Ok(out.transfers(&snapshot.transfers[..count]));
        }
        Command::Queue(Queue::List) => {
            let waiting = |transfer: &Transfer| transfer.status == Status::Queued;
            return Ok(out.transfers(&snapshot.transfers.into_iter().filter(waiting).collect::<Vec<_>>()));
        }
        Command::Requests | Command::Guest(Guest::List) => return Ok(out.requests(&snapshot)),
        Command::Send { to, follow_symlinks, detach, fleet_spki, paths } => {
            let paths = paths.iter().map(std::path::absolute).collect::<std::io::Result<_>>()?;
            let request = Request::Send { to: recipient(to, fleet_spki), paths, follow_symlinks };
            return send(&mut client, request, detach, out).await;
        }
        Command::SendText { to, fleet_spki, text } => {
            let text = match text {
                Some(text) => text,
                None => {
                    let mut text = String::new();
                    std::io::stdin().read_to_string(&mut text)?;
                    text
                }
            };
            return send(&mut client, Request::SendText { to: recipient(to, fleet_spki), text }, false, out).await;
        }
        Command::Pair(Pair::Open) => {
            let invitation = client.call(&Request::PairOpen).await?;
            out.invitation(&invitation);
            return follow_pairing(&mut client, out).await;
        }
        Command::Pair(Pair::Join { link }) => {
            client.call(&Request::PairJoin { uri: link }).await?;
            return follow_pairing(&mut client, out).await;
        }
        Command::Pair(Pair::Request { device }) => {
            client.call(&Request::PairRequest { to: device }).await?;
            return follow_pairing(&mut client, out).await;
        }
        Command::Pair(Pair::Cancel) => Request::PairCancel,
        Command::Cancel { id } | Command::Queue(Queue::Cancel { id }) => {
            Request::CancelTransfer { id: transfer_id(&snapshot, &id)? }
        }
        Command::Retry { id } => Request::RetryTransfer { id: transfer_id(&snapshot, &id)? },
        Command::Clear => Request::ClearTransfers,
        Command::Accept { id } | Command::Guest(Guest::Accept { id }) => {
            Request::Answer { id, accept: true, block: false }
        }
        Command::Decline { id, block } | Command::Guest(Guest::Decline { id, block }) => {
            Request::Answer { id, accept: false, block }
        }
        Command::Remove { device } | Command::Fleet(Fleet::Revoke { device }) => {
            Request::RemoveDevice { id: own_device(&snapshot, device)? }
        }
        Command::Rename { name } => Request::SetName { name },
        Command::Visibility { mode } => Request::SetVisibility {
            visibility: match mode {
                Mode::Everyone => Visibility::Everyone,
                Mode::FleetOnly => Visibility::FleetOnly,
                Mode::Stealth => Visibility::Stealth,
            },
        },
        Command::Folder { path } => Request::SetReceiveDir { path: std::path::absolute(path)? },
        Command::Report { path } | Command::Diag(Diag::Export { path }) => {
            Request::ExportDiagnostics { path: std::path::absolute(path)? }
        }
    };
    let result = client.call(&request).await?;
    if out.json {
        println!("{result}");
    }
    Ok(true)
}

/// Up to version 0.1.4, own devices were named by their address and key.
fn recipient(to: String, key: Option<String>) -> String {
    key.map_or(to.clone(), |key| format!("{key}@{to}"))
}

fn own_device(snapshot: &Snapshot, name: String) -> Result<String> {
    let mut matching = snapshot.devices.iter().filter(|known| known.trusted && known.name == name);
    match (matching.next(), matching.next()) {
        (Some(device), None) => Ok(device.id.clone()),
        (None, _) => Ok(name),
        _ => {
            let detail = format!("several devices are called {name}; use the id from: nearlane devices --json");
            Err(ApiError::new(ErrorCode::InvalidRequest, detail))
        }
    }
}

/// Transfers are listed with the beginning of their id, which is enough to name them.
fn transfer_id(snapshot: &Snapshot, start: &str) -> Result<String> {
    let mut matching = snapshot.transfers.iter().filter(|transfer| transfer.id.starts_with(start));
    match (matching.next(), matching.next()) {
        (Some(transfer), None) => Ok(transfer.id.clone()),
        _ => Err(ApiError::new(ErrorCode::NotFound, format!("no single transfer starts with {start}"))),
    }
}

async fn send(client: &mut Client, request: Request, detach: bool, out: &Output) -> Result<bool> {
    let started = client.call(&request).await?;
    let id = started["id"].as_str().unwrap_or_default().to_owned();
    if detach {
        println!("{}", if out.json { started.to_string() } else { id });
        return Ok(true);
    }
    let mut revision = None;
    let mut interrupted = false;
    let mut delayed = false;
    loop {
        let snapshot = tokio::select! {
            snapshot = client.snapshot(revision) => snapshot?,
            // The reply to the interrupted request would be taken for the next one.
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                interrupted = true;
                client.reconnect().await?;
                client.call(&Request::CancelTransfer { id: id.clone() }).await?;
                revision = None;
                continue;
            }
        };
        revision = Some(snapshot.revision);
        let transfer = snapshot.transfers.into_iter().find(|transfer| transfer.id == id);
        let transfer = transfer.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "the transfer was dismissed"))?;
        out.progress(&transfer);
        // On a terminal, the line above says so.
        let waits = transfer.status == Status::Queued && transfer.error.is_some();
        if waits && !std::mem::replace(&mut delayed, true) && !std::io::stderr().is_terminal() {
            out.note(&out.transfer(&transfer));
        }
        if transfer.status.is_over() {
            return Ok(transfer.status == Status::Completed);
        }
    }
}

async fn follow_pairing(client: &mut Client, out: &Output) -> Result<bool> {
    let mut revision = None;
    let mut shown = None;
    loop {
        let snapshot = client.snapshot(revision).await?;
        revision = Some(snapshot.revision);
        let Some(attempt) = snapshot.pairing.attempt else {
            match snapshot.pairing.invitation {
                Some(_) => continue,
                None => return Err(ApiError::new(ErrorCode::PairingExpired, "the invitation has expired")),
            }
        };
        let now = (attempt.status, attempt.code.clone());
        if shown.as_ref() == Some(&now) {
            continue;
        }
        shown = Some(now);
        let words = out.words;
        match attempt.status {
            PairingStatus::Connecting => out.note(words.pair_connecting()),
            PairingStatus::Waiting => out.note(&words.pair_waiting(&attempt.peer_name)),
            PairingStatus::Comparing => {
                let code = attempt.code.unwrap_or_default();
                eprintln!("{code}\n{} [y/N] ", words.pair_compare(&attempt.peer_name));
                let answer = tokio::task::spawn_blocking(|| {
                    let mut answer = String::new();
                    std::io::stdin().read_line(&mut answer).map(|_| answer)
                });
                let same = answer.await.is_ok_and(|answer| {
                    answer.is_ok_and(|answer| matches!(&*answer.trim().to_lowercase(), "y" | "yes" | "是"))
                });
                // The answer was about this code, not about one from an attempt since.
                let current = client.snapshot(None).await?.pairing.attempt;
                let current = current.filter(|now| now.status == PairingStatus::Comparing);
                if current.is_none_or(|now| now.code.as_ref() != Some(&code)) {
                    continue;
                }
                client.call(if same { &Request::PairConfirm } else { &Request::PairCancel }).await?;
                if !same {
                    return Ok(false);
                }
            }
            PairingStatus::Paired => {
                if out.json {
                    println!("{}", json!({ "paired": attempt.peer_name }));
                } else {
                    println!("{}", words.pair_done(&attempt.peer_name));
                }
                return Ok(true);
            }
            PairingStatus::Failed => {
                let unknown = ApiError::new(ErrorCode::Internal, "no reason given");
                return Err(attempt.error.unwrap_or(unknown));
            }
        }
    }
}

/// Text from another device could otherwise control the terminal.
fn printable(text: &str) -> String {
    text.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

impl Output {
    fn status(&self, snapshot: &Snapshot) -> bool {
        let (words, device) = (self.words, &snapshot.this_device);
        if self.json {
            println!("{}", json!({ "version": snapshot.version, "this_device": device }));
            return true;
        }
        let addresses = device.addresses.iter().map(|address| format!("{}:{}", address.ip, device.port));
        println!("{}", device.name);
        for (name, value) in [
            (words.settings_visibility(), words.visibility(device.visibility).to_owned()),
            (words.settings_folder(), device.receive_dir.display().to_string()),
            (words.settings_address(), addresses.collect::<Vec<_>>().join(", ")),
        ] {
            println!("  {name}: {value}");
        }
        println!("  {}", words.settings_version(&snapshot.version));
        if device.addresses.is_empty() {
            println!("! {}", words.problem_network());
        }
        if device.vpn_active {
            println!("! {}", words.problem_vpn());
        }
        if let Some(error) = &device.discovery_error {
            println!("! {} ({})", words.error(error.code), printable(&error.detail));
        }
        true
    }

    fn devices(&self, devices: &[Device]) -> bool {
        let words = self.words;
        if self.json {
            println!("{}", json!(devices));
            return true;
        }
        let (mine, nearby): (Vec<_>, Vec<_>) = devices.iter().partition(|device| device.trusted);
        for (title, devices, none) in [
            (words.devices_mine(), mine, words.devices_mine_none()),
            (words.devices_nearby(), nearby, words.devices_nearby_hint()),
        ] {
            println!("{title}");
            if devices.is_empty() {
                println!("  {none}");
            }
            for device in devices {
                let state = if device.online { words.device_online() } else { words.device_offline() };
                println!("  {}  {state}  {}", device.name, device.address.as_deref().unwrap_or("-"));
            }
        }
        true
    }

    fn transfers(&self, transfers: &[Transfer]) -> bool {
        if self.json {
            println!("{}", json!(transfers));
        } else if transfers.is_empty() {
            println!("{}", self.words.activity_none());
        } else {
            for transfer in transfers {
                println!("{}", self.transfer(transfer));
            }
        }
        true
    }

    fn transfer(&self, transfer: &Transfer) -> String {
        let words = self.words;
        let mut line = format!(
            "{}  {}  {}  {}",
            &transfer.id[..8],
            words.status(transfer.status, transfer.direction),
            words.peer(transfer),
            words.content(transfer),
        );
        let total = format_bytes(transfer.bytes_total);
        if matches!(transfer.status, Status::Transferring) {
            let rate = words.transfer_rate(&format_bytes(transfer.bytes_per_sec));
            line += &format!("  {}  {rate}", words.transfer_progress(&format_bytes(transfer.bytes_done), &total));
        } else if transfer.bytes_total > 0 {
            line += &format!("  {total}");
        }
        for (count, text) in [
            (transfer.skipped, words.transfer_skipped(transfer.skipped)),
            (transfer.rejected, words.transfer_rejected(transfer.rejected)),
        ] {
            if count > 0 {
                line += &format!("  ! {text}");
            }
        }
        if transfer.status == Status::Waiting {
            match &transfer.code {
                Some(code) => line += &format!("  {}", words.transfer_compare(code)),
                None if !transfer.trusted => line += &format!("  ! {}", words.approval_no_code()),
                None => {}
            }
        }
        if let Some(err) = &transfer.error {
            line += &format!("  ! {}", words.error(err.code));
        }
        line
    }

    /// Redraws one line on a terminal, otherwise prints only the outcome.
    fn progress(&self, transfer: &Transfer) {
        let over = transfer.status.is_over();
        if self.json {
            if over {
                println!("{}", json!(transfer));
            }
        } else if std::io::stderr().is_terminal() {
            eprint!("\r\x1b[2K{}{}", self.transfer(transfer), if over { "\n" } else { "" });
            let _ = std::io::stderr().flush();
        } else if over {
            println!("{}", self.transfer(transfer));
        }
    }

    fn requests(&self, snapshot: &Snapshot) -> bool {
        use nearlane_core::ApprovalKind;
        let words = self.words;
        if self.json {
            println!("{}", json!(snapshot.approvals));
            return true;
        }
        for request in &snapshot.approvals {
            let name = &request.peer_name;
            let question = match request.kind {
                ApprovalKind::Files => words.approval_files(request.entries_total, name),
                ApprovalKind::Text => words.approval_text(name).clone(),
                ApprovalKind::Pairing => words.approval_pairing(name).clone(),
            };
            print!("{}  {question}", request.id);
            match request.code.as_str() {
                "" => println!("\n  ! {}", words.approval_no_code()),
                code => println!("  {}: {code}", words.approval_code()),
            }
            if !request.items.is_empty() {
                println!("  {}  {}", request.items.join(", "), format_bytes(request.bytes_total));
            }
            if let Some(text) = &request.text {
                println!("  {}", printable(text));
            }
            if request.has_executable {
                println!("  ! {}", words.approval_programs());
            }
        }
        true
    }

    fn invitation(&self, invitation: &Value) {
        let uri = invitation["uri"].as_str().unwrap_or_default();
        if self.json {
            println!("{invitation}");
            return;
        }
        if let Ok(code) = qrcode::QrCode::with_error_correction_level(uri, qrcode::EcLevel::L) {
            println!("{}", code.render::<qrcode::render::unicode::Dense1x2>().build());
        }
        println!("{}\n{uri}", self.words.pair_show_hint());
    }

    fn note(&self, text: &str) {
        if !self.json {
            eprintln!("{text}");
        }
    }
}
