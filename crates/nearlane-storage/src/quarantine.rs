//! Metadata Application, Executable Bit Policy, and OS Quarantine Attributes (§6.5, §6.7).

use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use filetime::{FileTime, set_file_mtime};

use crate::path_rules::is_executable_filename;

/// Policy controlling quarantine marking and executable bits for a received session (§6.5, §6.7).
#[derive(Debug, Clone, Copy)]
pub struct SecurityMetadataPolicy {
    pub is_fleet: bool,
    /// Whether quarantine is requested for non-executable files (default true for both Fleet & Guest).
    /// Executable files are ALWAYS quarantined regardless of this flag (§6.7).
    pub attach_quarantine: bool,
    /// Whether Fleet user executable bit is preserved (false for Guest always; false by default on Linux §6.7).
    pub preserve_fleet_exec_bit: bool,
}

impl SecurityMetadataPolicy {
    pub fn guest() -> Self {
        Self {
            is_fleet: false,
            attach_quarantine: true,
            preserve_fleet_exec_bit: false,
        }
    }

    pub fn fleet_default() -> Self {
        Self {
            is_fleet: true,
            attach_quarantine: true,
            preserve_fleet_exec_bit: !cfg!(target_os = "linux"),
        }
    }
}

/// Apply mtime, sanitized POSIX permissions, and OS quarantine mark to a staged file before commit.
pub fn apply_file_metadata_and_quarantine(
    path: &Path,
    file_name: &str,
    mtime_ns: i64,
    remote_exec: bool,
    policy: SecurityMetadataPolicy,
) -> io::Result<()> {
    // 1. Preserve mtime (§6.5)
    if mtime_ns > 0 {
        let secs = mtime_ns / 1_000_000_000;
        let nanos = (mtime_ns % 1_000_000_000) as u32;
        let _ = set_file_mtime(path, FileTime::from_unix_time(secs, nanos));
    }

    // 2. Sanitize POSIX mode bits: NEVER keep setuid, setgid, or sticky bits (§6.5).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let keep_exec = policy.is_fleet && policy.preserve_fleet_exec_bit && remote_exec;
        let mode = if keep_exec { 0o744 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = remote_exec;
    }

    // 3. Quarantine marking (§6.5, §6.7):
    // Executable types are ALWAYS quarantined and CANNOT be exempted even for Fleet devices.
    let must_quarantine = policy.attach_quarantine || is_executable_filename(file_name);
    if must_quarantine {
        attach_os_quarantine(path)?;
    }

    Ok(())
}

/// Attach platform quarantine attribute (`com.apple.quarantine` on macOS, `Zone.Identifier` on Windows).
pub fn attach_os_quarantine(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        // Flag 0x0083 = quarantined, downloaded from network/peer, not user-approved
        let value = format!("0083;{ts:08x};Nearlane;");
        let path_c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))?;
        let name_c = CString::new("com.apple.quarantine").unwrap();
        let rc = unsafe {
            libc::setxattr(
                path_c.as_ptr(),
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            // Ignore ENOTSUP on filesystems without xattr support (e.g. FAT32)
            if err.raw_os_error() != Some(libc::ENOTSUP) {
                return Err(err);
            }
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let mut ads = path.as_os_str().to_os_string();
        ads.push(":Zone.Identifier");
        let content = "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=nearlane://local\r\n";
        let _ = fs::write(ads, content);
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (path, SystemTime::now(), UNIX_EPOCH);
        Ok(())
    }
}

/// Check if a file on macOS carries `com.apple.quarantine` (used in unit & integration tests).
#[cfg(target_os = "macos")]
pub fn has_macos_quarantine(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(path_c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let name_c = CString::new("com.apple.quarantine").unwrap();
    let sz = unsafe {
        libc::getxattr(
            path_c.as_ptr(),
            name_c.as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    sz > 0
}
