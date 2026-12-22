//! OS-hardened file primitives:
//! - [`StagingRoot`]: `openat` + `O_NOFOLLOW` traversal, so no symlink can redirect a write
//! - [`rename_noreplace`]: atomic rename that never overwrites
//! - [`sync_paths`] / [`sync_dir`]: power-loss durability at one device flush per batch, not per file

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::os::unix::{ffi::OsStrExt, fs::FileExt, io::AsRawFd};

use crate::path_rules::validate_rel_path;

/// Directory that received files are written beneath.
pub struct StagingRoot {
    path: PathBuf,
    /// Most recently used parent directory. Files arrive in directory order, so one entry avoids
    /// walking from the root for almost every file.
    #[cfg(unix)]
    last_parent: parking_lot::Mutex<Option<(String, std::sync::Arc<std::os::fd::OwnedFd>)>>,
}

impl StagingRoot {
    /// Create `path` (and its parents) if needed and open it.
    pub fn create(path: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&path)?;
        Ok(Self {
            path,
            #[cfg(unix)]
            last_parent: parking_lot::Mutex::new(None),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Create directory `rel_path` and any missing parents.
    pub fn create_dir(&self, rel_path: &str) -> io::Result<()> {
        validated(rel_path)?;
        #[cfg(unix)]
        {
            self.open_dir(rel_path, true).map(drop)
        }
        #[cfg(not(unix))]
        {
            fs::create_dir_all(self.path.join(rel_path))
        }
    }

    /// Open `rel_path` for reading and writing, creating it and its parents if missing.
    pub fn open_rw(&self, rel_path: &str, truncate: bool) -> io::Result<File> {
        self.open(rel_path, true, truncate)
    }

    /// Open an existing `rel_path` for reading.
    pub fn open_existing(&self, rel_path: &str) -> io::Result<File> {
        self.open(rel_path, false, false)
    }

    #[cfg(unix)]
    fn open(&self, rel_path: &str, create: bool, truncate: bool) -> io::Result<File> {
        use std::os::fd::FromRawFd;
        validated(rel_path)?;
        let (parent, name) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
        let dir = self.open_dir(parent, create)?;
        let mut flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
        flags |= if create { libc::O_RDWR | libc::O_CREAT } else { libc::O_RDONLY };
        if truncate {
            flags |= libc::O_TRUNC;
        }
        let name = c_string(name.as_bytes())?;
        // SAFETY: `dir` is an open directory and `name` is NUL-terminated for the whole call.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o644) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    #[cfg(not(unix))]
    fn open(&self, rel_path: &str, create: bool, truncate: bool) -> io::Result<File> {
        validated(rel_path)?;
        let full = self.path.join(rel_path);
        if create && let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        // Windows sets the time of a file only for those who may write to it.
        OpenOptions::new().read(true).write(true).create(create).truncate(truncate).open(full)
    }

    /// Open directory `rel` one segment at a time, refusing symlinks at every step.
    #[cfg(unix)]
    fn open_dir(&self, rel: &str, create: bool) -> io::Result<std::sync::Arc<std::os::fd::OwnedFd>> {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::sync::Arc;

        const DIR_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        if let Some((path, fd)) = self.last_parent.lock().as_ref()
            && path == rel
        {
            return Ok(Arc::clone(fd));
        }
        let mut dir: OwnedFd = File::open(&self.path)?.into();
        for segment in rel.split('/').filter(|s| !s.is_empty()) {
            let segment = c_string(segment.as_bytes())?;
            if create {
                // SAFETY: `dir` is an open directory and `segment` is NUL-terminated.
                let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), segment.as_ptr(), 0o755) };
                if rc < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::AlreadyExists {
                        return Err(err);
                    }
                }
            }
            // SAFETY: as above; `O_NOFOLLOW` makes a planted symlink fail instead of being followed.
            let fd = unsafe { libc::openat(dir.as_raw_fd(), segment.as_ptr(), DIR_FLAGS | libc::O_NOFOLLOW) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
            dir = unsafe { OwnedFd::from_raw_fd(fd) };
        }
        let dir = Arc::new(dir);
        *self.last_parent.lock() = Some((rel.to_string(), Arc::clone(&dir)));
        Ok(dir)
    }
}

fn validated(rel_path: &str) -> io::Result<()> {
    validate_rel_path(rel_path).map(drop).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))
}

#[cfg(unix)]
fn c_string(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))
}

/// Write all of `data` at `offset` without moving a shared cursor.
pub fn write_all_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        file.write_all_at(data, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < data.len() {
            match file.seek_write(&data[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

/// Fill `buf` from `offset` without moving a shared cursor.
pub fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        file.read_exact_at(buf, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match file.seek_read(&mut buf[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

/// Set `file` to its final `size`, reserving blocks where the filesystem supports it.
pub fn preallocate(file: &File, size: u64) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        let mut store = libc::fstore_t {
            fst_flags: libc::F_ALLOCATEALL,
            fst_posmode: libc::F_PEOFPOSMODE,
            fst_offset: 0,
            fst_length: size as libc::off_t,
            fst_bytesalloc: 0,
        };
        // SAFETY: `store` outlives the call. Failure only loses the contiguity hint.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut store) };
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: plain syscall on an open descriptor. Unsupported filesystems fall back to `set_len`.
        unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, size as libc::off_t) };
    }
    file.set_len(size)
}

/// Push files, and on Unix the directories listing them, to stable storage. Follow with
/// [`sync_dir`], which issues the device flush that makes them survive power loss on Apple platforms.
pub fn sync_paths(paths: &[PathBuf]) -> io::Result<()> {
    /// Above this many files, one `syncfs` beats syncing files one at a time. Not on Android, where
    /// the shared storage refuses it.
    #[cfg(target_os = "linux")]
    const SYNCFS_THRESHOLD: usize = 32;

    #[cfg(target_os = "linux")]
    if paths.len() > SYNCFS_THRESHOLD {
        let any = File::open(&paths[0])?;
        // SAFETY: plain syscall on an open descriptor.
        if unsafe { libc::syncfs(any.as_raw_fd()) } == 0 {
            return Ok(());
        }
        // Refused, or something could not be written. The files themselves tell which.
    }

    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let per_worker = paths.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(per_worker)
            .map(|batch| scope.spawn(move || batch.iter().try_for_each(|p| sync_path(p))))
            .collect();
        handles.into_iter().try_for_each(|h| h.join().unwrap_or_else(|_| Err(io::Error::other("sync worker panicked"))))
    })
}

fn sync_path(path: &Path) -> io::Result<()> {
    // `FlushFileBuffers` needs write access.
    let file = OpenOptions::new().read(true).write(cfg!(windows)).open(path)?;
    #[cfg(target_vendor = "apple")]
    {
        // `File::sync_all` is `F_FULLFSYNC` on Apple platforms: a full device flush per file.
        // `fsync` hands the data to the drive; the batch's single `F_FULLFSYNC` drains the drive.
        // SAFETY: plain syscall on an open descriptor.
        check(unsafe { libc::fsync(file.as_raw_fd()) })
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        file.sync_all()
    }
}

/// Make the entries of `dir` durable. On Apple platforms this also flushes the drive's cache.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        // `sync_all` is `F_FULLFSYNC` on Apple platforms and falls back to `fsync` below.
        let dir = File::open(dir)?;
        #[cfg(target_vendor = "apple")]
        if dir.sync_all().is_err() {
            // Network and FAT volumes reject `F_FULLFSYNC`.
            // SAFETY: plain syscall on an open descriptor.
            return check(unsafe { libc::fsync(dir.as_raw_fd()) });
        }
        #[cfg(not(target_vendor = "apple"))]
        dir.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        // NTFS journals directory entries; there is no directory handle to flush.
        let _ = dir;
        Ok(())
    }
}

#[cfg(unix)]
fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Atomically rename `src` to `dst`, failing with `AlreadyExists` instead of replacing anything.
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    {
        let (from, to) = (c_string(src.as_os_str().as_bytes())?, c_string(dst.as_os_str().as_bytes())?);
        #[cfg(target_vendor = "apple")]
        // SAFETY: both paths are NUL-terminated for the whole call.
        let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(not(target_vendor = "apple"))]
        // SAFETY: both paths are NUL-terminated for the whole call.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // FAT, network and FUSE volumes may not implement the exclusive flag.
        if !matches!(err.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL | libc::ENOSYS)) {
            return Err(err);
        }
    }
    rename_onto_reservation(src, dst)
}

/// Claim `dst` with an exclusively created placeholder, then rename over that placeholder.
/// Unlike an existence check, a concurrent writer cannot slip in between.
fn rename_onto_reservation(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::symlink_metadata(src)?.is_dir() {
        if cfg!(windows) {
            // Windows never renames onto an existing directory.
            return match dst.try_exists()? {
                true => Err(io::ErrorKind::AlreadyExists.into()),
                false => fs::rename(src, dst),
            };
        }
        fs::create_dir(dst)?;
        return fs::rename(src, dst).inspect_err(|_| drop(fs::remove_dir(dst)));
    }
    OpenOptions::new().write(true).create_new(true).open(dst)?;
    fs::rename(src, dst).inspect_err(|_| drop(fs::remove_file(dst)))
}

/// Bytes available to this user on the volume containing `path`.
pub fn available_disk_space(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        let path = c_string(path.as_os_str().as_bytes())?;
        // SAFETY: `statvfs` is plain data, and `path` and `st` outlive the call.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        check(unsafe { libc::statvfs(path.as_ptr(), &mut st) })?;
        #[allow(clippy::unnecessary_cast)] // Field widths differ between Unix targets.
        Ok((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(
                directory: *const u16,
                available_to_caller: *mut u64,
                total: *mut u64,
                total_free: *mut u64,
            ) -> i32;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut available = 0;
        // SAFETY: `wide` is NUL-terminated; the API documents the last two outputs as optional.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(available) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn planted_symlinks_never_redirect_a_write() {
        let tmp = TempDir::new().unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("victim"), "original").unwrap();
        let root = StagingRoot::create(tmp.path().join("root")).unwrap();
        std::os::unix::fs::symlink(&outside, root.path().join("dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("victim"), root.path().join("file")).unwrap();

        assert!(root.open_rw("dir/new", true).is_err());
        assert!(root.create_dir("dir/sub").is_err());
        assert!(root.open_rw("file", true).is_err());
        assert!(root.open_rw("../escape", true).is_err());
        assert_eq!(fs::read_to_string(outside.join("victim")).unwrap(), "original");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    }

    #[test]
    fn rename_never_replaces_with_or_without_kernel_support() {
        for rename in [rename_noreplace, rename_onto_reservation] {
            let tmp = TempDir::new().unwrap();
            let at = |name: &str| tmp.path().join(name);
            fs::write(at("a"), "new").unwrap();
            fs::write(at("taken"), "old").unwrap();
            fs::create_dir(at("dir")).unwrap();
            fs::write(at("dir/f"), "x").unwrap();
            fs::create_dir(at("taken-dir")).unwrap();

            assert_eq!(rename(&at("a"), &at("taken")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(at("taken")).unwrap(), "old");
            assert_eq!(rename(&at("dir"), &at("taken-dir")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);

            rename(&at("a"), &at("b")).unwrap();
            assert_eq!(fs::read_to_string(at("b")).unwrap(), "new");
            rename(&at("dir"), &at("moved")).unwrap();
            assert_eq!(fs::read_to_string(at("moved/f")).unwrap(), "x");
        }
    }
}
