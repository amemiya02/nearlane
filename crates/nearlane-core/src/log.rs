//! A small log for bug reports. It holds codes and numbers, never names, paths or contents, and
//! never leaves the device by itself.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use nearlane_identity::now_unix_ms;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tracing::debug;

/// The log is cut in half when it reaches twice this size.
const MAX_BYTES: u64 = 512 * 1024;

pub(crate) struct EventLog(Mutex<PathBuf>);

impl EventLog {
    pub fn new(data_dir: &Path) -> Self {
        // Version 0.1 wrote names and up to 50 MB here.
        let _ = fs::remove_dir_all(data_dir.join("logs"));
        Self(Mutex::new(data_dir.join("events.log")))
    }

    pub fn add(&self, event: &str, fields: Value) {
        debug!(event, %fields);
        let path = self.0.lock();
        let line = json!({ "at": now_unix_ms(), "event": event, "fields": fields });
        let written = OpenOptions::new().create(true).append(true).open(&*path).and_then(|mut file| {
            writeln!(file, "{line}")?;
            file.metadata()
        });
        if written.is_ok_and(|meta| meta.len() > MAX_BYTES) {
            let _ = fs::rename(&*path, path.with_extension("log.old"));
        }
    }

    fn lines(&self) -> Vec<Value> {
        let path = self.0.lock();
        let files = [path.with_extension("log.old"), path.clone()];
        let text: String = files.iter().filter_map(|file| fs::read_to_string(file).ok()).collect();
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    pub fn export(&self, to: &Path, state: Value) -> io::Result<()> {
        let report = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "state": state,
            "events": self.lines(),
        });
        fs::write(to, serde_json::to_vec_pretty(&report)?)
    }
}
