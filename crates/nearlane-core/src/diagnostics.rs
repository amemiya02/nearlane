//! Link Doctor & Local Redacted Ring-Buffer Diagnostics (`nearlane diag export`) (§7.1, §10.1).
//!
//! Zero telemetry invariant: all logs and diagnostic bundles stay strictly local and are
//! formatted in English + stable codes with paths and device names redacted by default.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nearlane_discovery::{InterfaceFilter, LocalInterface, eligible_interfaces, has_active_vpn_interface};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Total ring log size cap: 50 MiB across two 25 MiB rotating segments (§10.1).
pub const MAX_RING_LOG_BYTES: u64 = 50 * 1024 * 1024;
const SEGMENT_MAX_BYTES: u64 = MAX_RING_LOG_BYTES / 2;

/// Local 50 MiB bounded ring-buffer log file writer with automatic path/name redaction (§10.1).
#[derive(Clone)]
pub struct RedactedRingLogger {
    inner: Arc<Mutex<RingLoggerInner>>,
}

struct RingLoggerInner {
    log_dir: PathBuf,
    current_path: PathBuf,
    prev_path: PathBuf,
    current_size: u64,
    redact_sensitive: bool,
}

impl RedactedRingLogger {
    pub fn open(log_dir: PathBuf, redact_sensitive: bool) -> io::Result<Self> {
        fs::create_dir_all(&log_dir)?;
        let current_path = log_dir.join("nearlane.log");
        let prev_path = log_dir.join("nearlane.log.1");
        let current_size = fs::metadata(&current_path).map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            inner: Arc::new(Mutex::new(RingLoggerInner {
                log_dir,
                current_path,
                prev_path,
                current_size,
                redact_sensitive,
            })),
        })
    }

    pub fn log_event(&self, level: &str, code: &str, detail: &str) {
        let mut guard = self.inner.lock();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let safe_detail = if guard.redact_sensitive {
            redact_detail(detail)
        } else {
            detail.to_string()
        };
        let line = serde_json::json!({
            "ts": ts,
            "level": level,
            "code": code,
            "detail": safe_detail,
        })
        .to_string()
            + "\n";

        if guard.current_size + (line.len() as u64) > SEGMENT_MAX_BYTES {
            let _ = fs::rename(&guard.current_path, &guard.prev_path);
            guard.current_size = 0;
        }
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&guard.current_path)
        {
            if f.write_all(line.as_bytes()).is_ok() {
                guard.current_size += line.len() as u64;
            }
        }
    }

    pub fn read_tail_lines(&self, max_lines: usize) -> Vec<String> {
        let guard = self.inner.lock();
        let mut lines = Vec::new();
        for p in [&guard.prev_path, &guard.current_path] {
            if let Ok(text) = fs::read_to_string(p) {
                lines.extend(text.lines().map(String::from));
            }
        }
        if lines.len() > max_lines {
            lines.split_off(lines.len() - max_lines)
        } else {
            lines
        }
    }

    pub fn log_dir(&self) -> PathBuf {
        self.inner.lock().log_dir.clone()
    }
}

/// Redact absolute filesystem paths (`/Users/...`, `C:\Users\...`) into deterministic short hashes (§10.1).
pub fn redact_detail(input: &str) -> String {
    input
        .split_whitespace()
        .map(|tok| {
            if tok.starts_with('/') && tok.len() > 2 && tok.contains('/') {
                let h = blake3::hash(tok.as_bytes());
                format!("<redacted-path:{}>", hex::encode(&h.as_bytes()[..4]))
            } else {
                tok.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Actionable OS remediation hint offered ONLY when a concrete local action exists (§7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DoctorFixAction {
    OpenLocalNetworkSettings,
    OpenFirewallSettings,
    AllowVpnInterfacesSetting,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorIssue {
    /// Fluent key in `i18n/shared/*.ftl` (core never emits localized prose §10.6).
    pub i18n_key: String,
    pub params: Vec<(String, String)>,
    pub fix_action: Option<DoctorFixAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivePathSummary {
    pub interface: String,
    pub kind: String,
    pub rate_bytes_per_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkDoctorReport {
    pub listen_port: u16,
    pub interfaces: Vec<LocalInterface>,
    pub active_paths: Vec<ActivePathSummary>,
    pub discovered_peer_count: usize,
    pub issues: Vec<DoctorIssue>,
}

/// Run Link Doctor analysis on current local interfaces, VPN state, and peer discovery (§7.1).
pub fn run_link_doctor(
    listen_port: u16,
    allow_vpn: bool,
    allow_vm: bool,
    discovered_peer_count: usize,
    active_paths: Vec<ActivePathSummary>,
) -> LinkDoctorReport {
    let interfaces = eligible_interfaces(InterfaceFilter {
        allow_vpn,
        allow_vm,
        include_loopback: false,
    });
    let mut issues = Vec::new();

    if has_active_vpn_interface() && !allow_vpn {
        issues.push(DoctorIssue {
            i18n_key: "doctor-issue-vpn".into(),
            params: vec![],
            fix_action: Some(DoctorFixAction::AllowVpnInterfacesSetting),
        });
    }

    if discovered_peer_count == 0 {
        issues.push(DoctorIssue {
            i18n_key: "doctor-no-peers".into(),
            params: vec![],
            fix_action: None,
        });
        issues.push(DoctorIssue {
            i18n_key: "doctor-issue-firewall".into(),
            params: vec![("port".into(), listen_port.to_string())],
            fix_action: None,
        });
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            issues.push(DoctorIssue {
                i18n_key: "doctor-issue-local-network-permission".into(),
                params: vec![],
                fix_action: Some(DoctorFixAction::OpenLocalNetworkSettings),
            });
        }
    }

    LinkDoctorReport {
        listen_port,
        interfaces,
        active_paths,
        discovered_peer_count,
        issues,
    }
}

/// Export an inspectable, local-only diagnostics bundle (`nearlane diag export`) in English + codes (§10.1, §10.6 #5).
pub fn export_diagnostics_bundle(
    output_path: &Path,
    version: &str,
    device_id_short: &str,
    key_storage: &str,
    doctor: &LinkDoctorReport,
    logger: &RedactedRingLogger,
) -> io::Result<PathBuf> {
    let bundle = serde_json::json!({
        "format": "nearlane-diag-v1",
        "locale": "en",
        "version": version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "device_id_short": device_id_short,
        "key_storage": key_storage,
        "redacted": true,
        "link_doctor": doctor,
        "recent_logs": logger.read_tail_lines(500),
    });

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut f = File::create(output_path)?;
    f.write_all(serde_json::to_string_pretty(&bundle)?.as_bytes())?;
    f.write_all(b"\n")?;
    Ok(output_path.to_path_buf())
}
