//! File-system calls whose meaning depends on the OS: which file a name
//! points at, whether a folder is the user's own, free space, and making a
//! rename durable. The decisions (what to refuse, what to log) stay in the
//! callers; this module only answers.
//!
//! Every function here makes exactly the system calls the callers made
//! before they moved here, and no others: one that takes a `Metadata` the
//! caller already has makes none.

use std::ffi::CString;
use std::fs::{File, Metadata};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::platform::LinkMode;

/// Write permission for group or others.
const GROUP_OTHER_WRITE: u32 = 0o022;

/// Which file on which volume: equal for two names of the same file, and
/// different once another file is renamed over the name. macOS: the device
/// and the inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileKey {
    device: u64,
    inode: u64,
}

/// Moves on every write, rename and `chmod`, and cannot be set back by
/// `cp -p` or `touch`. macOS: the status-change time (seconds, nanoseconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeStamp {
    seconds: i64,
    nanos: i64,
}

/// What tells one version of a file from another, beyond its size and
/// modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub key: FileKey,
    pub changed: ChangeStamp,
}

impl FileIdentity {
    fn of(metadata: &Metadata) -> Self {
        Self {
            key: FileKey {
                device: metadata.dev(),
                inode: metadata.ino(),
            },
            changed: ChangeStamp {
                seconds: metadata.ctime(),
                nanos: metadata.ctime_nsec(),
            },
        }
    }

    /// A made-up identity for tests of the decisions built on it.
    #[cfg(test)]
    pub fn for_test(device: u64, inode: u64, changed: (i64, i64)) -> Self {
        Self {
            key: FileKey { device, inode },
            changed: ChangeStamp {
                seconds: changed.0,
                nanos: changed.1,
            },
        }
    }
}

/// The identity of an open file whose `metadata` the caller already read
/// from it. macOS: taken from `metadata`, no system call (`file` is for
/// OSes that need the handle); never fails.
pub fn opened_identity(_file: &File, metadata: &Metadata) -> std::io::Result<FileIdentity> {
    Ok(FileIdentity::of(metadata))
}

/// Looks at `path` once and returns its metadata with its identity.
/// macOS: one `stat` ([`LinkMode::Follow`]) or `lstat`
/// ([`LinkMode::NoFollow`]).
pub fn path_identity(path: &Path, links: LinkMode) -> std::io::Result<(Metadata, FileIdentity)> {
    let metadata = match links {
        LinkMode::Follow => std::fs::metadata(path)?,
        LinkMode::NoFollow => std::fs::symlink_metadata(path)?,
    };
    let identity = FileIdentity::of(&metadata);
    Ok((metadata, identity))
}

/// True when the folder whose `metadata` the caller read is the user's own
/// and not writable by group or others. macOS: owner uid is the effective
/// uid and the mode has no group/other write bit (`folder` is not used).
pub fn folder_is_private(_folder: &Path, metadata: &Metadata) -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    metadata.uid() == euid && metadata.mode() & GROUP_OTHER_WRITE == 0
}

/// Bytes an unprivileged process may still write on the volume of `path`
/// (`f_bavail * f_bsize` from statfs, whose counts are 64-bit on macOS).
/// `path` must exist.
pub fn free_space(path: &Path) -> std::io::Result<u64> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let mut stats = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `c_path` is a NUL-terminated string that outlives the call, and
    // `stats` points at writable memory of the struct's size.
    let status = unsafe { libc::statfs(c_path.as_ptr(), stats.as_mut_ptr()) };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: statfs returned 0, so it filled the struct (and it started
    // zeroed, so every field is initialized either way).
    let stats = unsafe { stats.assume_init() };
    Ok(stats.f_bavail.saturating_mul(u64::from(stats.f_bsize)))
}

/// Makes renames inside `folder` durable. macOS: open the folder and fsync
/// it.
pub fn sync_dir(folder: &Path) -> std::io::Result<()> {
    File::open(folder).and_then(|folder| folder.sync_all())
}
