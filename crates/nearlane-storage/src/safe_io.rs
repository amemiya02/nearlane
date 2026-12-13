//! OS-hardened Safe I/O Primitives (§6.1, §6.2, §6.4):
//! - Step-by-step `openat` + `O_NOFOLLOW` beneath root fd (no symlink traversal)
//! - Atomic non-replacing rename (`renamex_np(RENAME_EXCL)` on macOS, `renameat2(RENAME_NOREPLACE)` on Linux)
//! - Platform batch durability sync (`F_FULLFSYNC` on macOS, `syncfs` on Linux, `FlushFileBuffers` on Windows)
//! - Positional `pwrite` + best-effort preallocation (`F_PREALLOCATE` / `fallocate`)
//! - Free disk space preflight (`statvfs`) and OS Trash relocation for Drop-Folder Overwrite Mode

#[cfg(unix)]
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(unix)]
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

#[cfg(unix)]
use crate::path_rules::PathRuleError;
use crate::path_rules::validate_rel_path;

/// Create intermediate directories and open/create a target file strictly beneath `root_dir`,
/// traversing step-by-step with `openat` + `O_NOFOLLOW` so symlinks can NEVER escape `root_dir` (§6.4).
#[cfg(unix)]
pub fn open_file_beneath_root(
    root_dir: &Path,
    rel_path: &str,
    create: bool,
    truncate: bool,
) -> io::Result<File> {
    let segments = validate_rel_path(rel_path)
        .map_err(|e: PathRuleError| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;

    let root_c = CString::new(root_dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in root_dir"))?;
    let root_fd_raw = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut cur_dir = unsafe { OwnedFd::from_raw_fd(root_fd_raw) };

    // Traverse/create parent directories step-by-step with O_NOFOLLOW
    for dir_seg in &segments[..segments.len() - 1] {
        let seg_c = CString::new(dir_seg.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in segment"))?;
        if create {
            let mk = unsafe { libc::mkdirat(cur_dir.as_raw_fd(), seg_c.as_ptr(), 0o755) };
            if mk < 0 {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
            }
        }
        let next_raw = unsafe {
            libc::openat(
                cur_dir.as_raw_fd(),
                seg_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            return Err(io::Error::last_os_error());
        }
        cur_dir = unsafe { OwnedFd::from_raw_fd(next_raw) };
    }

    let file_seg = segments[segments.len() - 1];
    let file_c = CString::new(file_seg.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in filename"))?;
    let mut flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if create {
        flags |= libc::O_CREAT;
    }
    if truncate {
        flags |= libc::O_TRUNC;
    }
    let fd_raw = unsafe { libc::openat(cur_dir.as_raw_fd(), file_c.as_ptr(), flags, 0o644) };
    if fd_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd_raw) })
}

/// Create an empty directory strictly beneath `root_dir` using `mkdirat` + `openat(O_NOFOLLOW)`.
#[cfg(unix)]
pub fn create_dir_beneath_root(root_dir: &Path, rel_path: &str) -> io::Result<()> {
    let segments = validate_rel_path(rel_path)
        .map_err(|e: PathRuleError| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;

    let root_c = CString::new(root_dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in root_dir"))?;
    let root_fd_raw = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut cur_dir = unsafe { OwnedFd::from_raw_fd(root_fd_raw) };

    for seg in segments {
        let seg_c = CString::new(seg.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in segment"))?;
        let mk = unsafe { libc::mkdirat(cur_dir.as_raw_fd(), seg_c.as_ptr(), 0o755) };
        if mk < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::AlreadyExists {
                return Err(err);
            }
        }
        let next_raw = unsafe {
            libc::openat(
                cur_dir.as_raw_fd(),
                seg_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            return Err(io::Error::last_os_error());
        }
        cur_dir = unsafe { OwnedFd::from_raw_fd(next_raw) };
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn open_file_beneath_root(
    root_dir: &Path,
    rel_path: &str,
    create: bool,
    truncate: bool,
) -> io::Result<File> {
    let segments = validate_rel_path(rel_path)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let mut full = root_dir.to_path_buf();
    for seg in &segments[..segments.len() - 1] {
        full.push(seg);
        if create {
            fs::create_dir_all(&full)?;
        }
    }
    full.push(segments[segments.len() - 1]);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(truncate)
        .open(full)
}

#[cfg(not(unix))]
pub fn create_dir_beneath_root(root_dir: &Path, rel_path: &str) -> io::Result<()> {
    let segments = validate_rel_path(rel_path)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let mut full = root_dir.to_path_buf();
    for seg in segments {
        full.push(seg);
    }
    fs::create_dir_all(full)
}

/// Write `data` at exact byte `offset` (thread-safe positional pwrite for out-of-order chunks).
#[cfg(unix)]
pub fn write_all_at_offset(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    file.write_all_at(data, offset)
}

#[cfg(windows)]
pub fn write_all_at_offset(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut written = 0usize;
    while written < data.len() {
        let n = file.seek_write(&data[written..], offset + written as u64)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write whole buffer at offset",
            ));
        }
        written += n;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn write_all_at_offset(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut f = file.try_clone()?;
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(data)
}

/// Preallocate space for a large file per §6.2 (`F_PREALLOCATE` + `F_NOCACHE` on macOS, `fallocate` on Linux).
pub fn preallocate_large_file(file: &File, size: u64) -> io::Result<()> {
    if size == 0 {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        // Best-effort F_PREALLOCATE contiguous then any; ignore failure on non-APFS volumes.
        let mut store = libc::fstore_t {
            fst_flags: libc::F_ALLOCATECONTIG,
            fst_posmode: libc::F_PEOFPOSMODE,
            fst_offset: 0,
            fst_length: size as libc::off_t,
            fst_bytesalloc: 0,
        };
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut store) };
        if rc < 0 {
            store.fst_flags = libc::F_ALLOCATEALL;
            let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut store) };
        }
        // §7.2 macOS: enable F_NOCACHE for large files to avoid polluting unified page cache.
        if size >= 4 * 1024 * 1024 {
            let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, size as libc::off_t) };
    }
    file.set_len(size)
}

/// Flush a single file's data to storage media.
pub fn fdatasync_file(file: &File) -> io::Result<()> {
    file.sync_data()
}

/// Open `path` with the OS-required access rights and flush data to storage media.
/// On Windows, `FlushFileBuffers` requires `GENERIC_WRITE` (`OpenOptions::write(true)`);
/// opening read-only with `File::open` fails with `ERROR_ACCESS_DENIED` (OS error 5).
pub fn sync_file_path_data(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let f = OpenOptions::new().write(true).open(path)?;
    #[cfg(not(windows))]
    let f = File::open(path)?;
    fdatasync_file(&f)
}

/// Platform batch durability sync before session commit (§6.1 #4):
/// - Linux/Android native: `syncfs` on staging directory fd
/// - macOS/iOS: per-file `fsync` + final `F_FULLFSYNC` on directory fd
/// - Windows: `FlushFileBuffers` per file
pub fn batch_sync_staging(staging_dir: &Path, file_paths: &[PathBuf]) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let _ = file_paths;
        let dir = File::open(staging_dir)?;
        let rc = unsafe { libc::syncfs(dir.as_raw_fd()) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        for p in file_paths {
            if let Ok(f) = OpenOptions::new().read(true).open(p) {
                f.sync_data()?;
            }
        }
        let dir = File::open(staging_dir)?;
        let rc = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_FULLFSYNC) };
        if rc != 0 {
            // Fall back to regular fsync on filesystems that don't support F_FULLFSYNC (e.g. tmpfs/NFS)
            dir.sync_all()?;
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        for p in file_paths {
            if p.exists() {
                let f = OpenOptions::new().write(true).open(p)?;
                f.sync_all()?;
            }
        }
        let _ = staging_dir;
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        for p in file_paths {
            if let Ok(f) = OpenOptions::new().read(true).open(p) {
                let _ = f.sync_all();
            }
        }
        let _ = staging_dir;
        Ok(())
    }
}

/// Sync a directory fd after rename so directory entries are durable on Unix (§6.1 #5).
pub fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let f = File::open(dir)?;
        #[cfg(target_os = "macos")]
        {
            let rc = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) };
            if rc == 0 {
                return Ok(());
            }
        }
        f.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Atomic rename that FAILS with `ErrorKind::AlreadyExists` if `dst` already exists (§6.1 #5).
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let src_c = CString::new(src.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in src"))?;
        let dst_c = CString::new(dst.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in dst"))?;
        let rc = unsafe { libc::renamex_np(src_c.as_ptr(), dst_c.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // Some virtual filesystems on macOS return ENOTSUP for renamex_np; fall back safely
        if err.raw_os_error() == Some(libc::ENOTSUP) {
            if dst.exists() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
            }
            return fs::rename(src, dst);
        }
        Err(err)
    }

    #[cfg(target_os = "linux")]
    {
        let src_c = CString::new(src.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in src"))?;
        let dst_c = CString::new(dst.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in dst"))?;
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                src_c.as_ptr(),
                libc::AT_FDCWD,
                dst_c.as_ptr(),
                1u32, // RENAME_NOREPLACE
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) {
            if dst.exists() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination exists"));
            }
            return fs::rename(src, dst);
        }
        Err(err)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if dst.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            ));
        }
        fs::rename(src, dst)
    }
}

/// Query free available bytes on the volume containing `path` (§6.1 #1).
pub fn available_disk_space(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        let target = if path.exists() {
            path
        } else {
            path.parent().unwrap_or(Path::new("/"))
        };
        let c_path = CString::new(target.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut st) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let avail = (st.f_bavail as u64).saturating_mul(st.f_frsize as u64);
        Ok(avail)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(u64::MAX)
    }
}

/// Move an existing file/directory into the user's system Trash (used by Drop-Folder Overwrite Mode §6.1, §6.7).
pub fn move_to_trash(path: &Path) -> io::Result<PathBuf> {
    if !path.exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "nothing to trash"));
    }
    let trash_dir = system_trash_dir()?;
    fs::create_dir_all(&trash_dir)?;
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nearlane-replaced".into());
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let dest = trash_dir.join(format!("{base}.{ts}.nearlane-trash"));
    match fs::rename(path, &dest) {
        Ok(()) => Ok(dest),
        Err(_) => {
            // Cross-device fallback: copy then remove
            if path.is_dir() {
                copy_dir_recursive(path, &dest)?;
                fs::remove_dir_all(path)?;
            } else {
                fs::copy(path, &dest)?;
                fs::remove_file(path)?;
            }
            Ok(dest)
        }
    }
}

fn system_trash_dir() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME not set"))?;
        Ok(PathBuf::from(home).join(".Trash"))
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(xdg).join("Trash/files"));
        }
        let home = std::env::var_os("HOME")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME not set"))?;
        Ok(PathBuf::from(home).join(".local/share/Trash/files"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Ok(std::env::temp_dir().join("nearlane-trash"))
    }
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// Generate a non-colliding increment name: `photo.jpg` -> `photo (2).jpg`, `folder` -> `folder (2)` (§6.1 #5).
/// Note: suffix is NEVER localized (§10.6 #4).
pub fn increment_conflict_name(original: &str, attempt: u32, is_dir: bool) -> String {
    if !is_dir {
        if let Some((stem, ext)) = original.rsplit_once('.') {
            if !stem.is_empty() && !ext.is_empty() {
                return format!("{stem} ({attempt}).{ext}");
            }
        }
    }
    format!("{original} ({attempt})")
}
