//! Modification time, permission bits and the OS "downloaded from elsewhere" mark.

use std::fs::{File, FileTimes};
use std::io;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// What a received file may carry over from its sender. Every file is quarantined regardless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetadataPolicy {
    /// Keep the owner-executable bit. Never true for guests.
    pub keep_exec: bool,
}

impl MetadataPolicy {
    pub const GUEST: Self = Self { keep_exec: false };
    /// Linux has no quarantine mark, so nothing there would stop a received program from running.
    pub const FLEET: Self = Self { keep_exec: !cfg!(any(target_os = "linux", target_os = "android")) };
}

/// Apply `mtime_ns`, sanitized permissions and the quarantine mark to a fully written file.
///
/// `path` must name the same file as `file`; only Windows uses it, for the alternate data stream.
pub fn apply_metadata(
    file: &File,
    path: &Path,
    mtime_ns: i64,
    sender_exec: bool,
    policy: MetadataPolicy,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Built from scratch, so setuid, setgid and sticky can never come through.
        let mode = if policy.keep_exec && sender_exec { 0o744 } else { 0o644 };
        file.set_permissions(PermissionsExt::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (sender_exec, policy);

    quarantine(file, path)?;

    // Last, because writing the mark would otherwise bump the time on Windows.
    if let Ok(ns @ 1..) = u64::try_from(mtime_ns)
        && let Some(time) = UNIX_EPOCH.checked_add(Duration::from_nanos(ns))
    {
        // Best effort: some volumes reject times outside their range.
        let _ = file.set_times(FileTimes::new().set_modified(time));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn quarantine(file: &File, _path: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    // 0x0083: quarantined, from another machine, not yet approved by the user.
    let value = format!("0083;{now:08x};Nearlane;");
    // SAFETY: the name is NUL-terminated and `value` outlives the call.
    let rc = unsafe {
        libc::fsetxattr(file.as_raw_fd(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0)
    };
    match io::Error::last_os_error() {
        // FAT and some network volumes have no extended attributes.
        err if rc != 0 && err.raw_os_error() != Some(libc::ENOTSUP) => Err(err),
        _ => Ok(()),
    }
}

#[cfg(windows)]
fn quarantine(_file: &File, path: &Path) -> io::Result<()> {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    // Best effort: FAT volumes have no alternate data streams.
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn quarantine(_file: &File, _path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_fleet_policy_can_keep_the_exec_bit_and_mtime_survives() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("run.sh");
        let mtime = 1_700_000_000_123_456_789;
        for (policy, exec, mode) in [
            (MetadataPolicy::GUEST, true, 0o644),
            (MetadataPolicy { keep_exec: true }, true, 0o744),
            (MetadataPolicy { keep_exec: true }, false, 0o644),
        ] {
            let file = File::create(&path).unwrap();
            apply_metadata(&file, &path, mtime, exec, policy).unwrap();
            let meta = file.metadata().unwrap();
            assert_eq!(meta.permissions().mode() & 0o7777, mode);
            let got = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
            assert_eq!(got.as_secs(), 1_700_000_000);
        }
    }
}
