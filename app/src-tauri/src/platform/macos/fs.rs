//! File-system calls whose meaning depends on the OS: owner-only files and
//! folders, opens that refuse a symlink or never block, which file a name
//! points at, whether a folder is the user's own, whether anyone else could
//! replace a folder on the way to it ([`chain`]), free space, and making a
//! rename durable. The decisions (what to refuse, what to log) stay in the
//! callers; this module only answers.
//!
//! Every function here makes exactly the system calls the callers made
//! before they moved here, and no others: one that takes a `Metadata` the
//! caller already has makes none.

use std::ffi::CString;
use std::fs::{DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::platform::{LinkMode, OpenFlags, PrivateFile};

mod chain;

pub use self::chain::{file_chain, folder_chain};

/// Mode of a folder only its owner may use.
pub const PRIVATE_DIR_MODE: u32 = 0o700;
/// Mode of a file only its owner may read and write.
pub const PRIVATE_FILE_MODE: u32 = 0o600;
/// rwx for user, group and others (no setuid / sticky bits).
const PERMISSION_BITS: u32 = 0o777;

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

    /// When the status last changed (the ctime); `None` before 1970.
    pub fn changed_at(&self) -> Option<SystemTime> {
        let seconds = u64::try_from(self.changed.seconds).ok()?;
        let nanos = u32::try_from(self.changed.nanos).ok()?;
        UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))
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

/// True when `folder` (a symlink followed) is a folder of the user's own
/// that group and others cannot write to; `Err` when it cannot be looked
/// at. macOS, the sequence `download::job` ran before it moved here: one
/// `stat`, then `geteuid`, then: a directory, owned by the effective uid,
/// with no group/other write bit.
pub fn folder_is_private(folder: &Path) -> std::io::Result<bool> {
    let metadata = std::fs::metadata(folder)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    Ok(metadata.is_dir() && metadata.uid() == euid && metadata.mode() & GROUP_OTHER_WRITE == 0)
}

/// Bytes an unprivileged process may still write on the volume of `path`
/// (`f_bavail * f_bsize` from statfs, whose counts are 64-bit on macOS).
/// `path` must exist.
pub fn free_space(path: &Path) -> std::io::Result<u64> {
    let stats = volume_of(path)?;
    Ok(stats.f_bavail.saturating_mul(u64::from(stats.f_bsize)))
}

/// One `statfs` of the volume `path` (a link followed) is on.
fn volume_of(path: &Path) -> std::io::Result<libc::statfs> {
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
    Ok(unsafe { stats.assume_init() })
}

/// Makes renames inside `folder` durable. macOS: open the folder and fsync
/// it.
pub fn sync_dir(folder: &Path) -> std::io::Result<()> {
    File::open(folder).and_then(|folder| folder.sync_all())
}

/// Renames `from`, which the caller holds open as `file`, to `to` (over
/// a file already there). macOS: one `rename` by path, as the caller made
/// before; POSIX renames an open file without trouble, so `file` is unused
/// (it is for OSes that rename through the handle).
pub fn rename_open(_file: &File, from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Creates `path` (and missing parents) with mode `0700` for the new
/// directories. An existing directory keeps its mode.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_DIR_MODE)
        .create(path)
}

/// Narrows an existing folder to its owner (`0700`). The caller has made
/// sure it is not a symlink.
pub fn restrict_dir(path: &Path) -> std::io::Result<()> {
    std::fs::set_permissions(path, Permissions::from_mode(PRIVATE_DIR_MODE))
}

/// Creates (or for [`PrivateFile::AppendLog`], opens) the owner-only file
/// `kind` names. macOS: exactly the open each caller made before, with mode
/// `0600`:
///
/// | kind | access | create | custom flags |
/// |---|---|---|---|
/// | `Temp` | write | new | none |
/// | `DownloadPart` | read, write | new | none |
/// | `AppendLog` | read, append | if missing | `O_NOFOLLOW \| O_NONBLOCK` |
/// | `NewNoFollow` | write | new | `O_NOFOLLOW` |
pub fn create_private_file(path: &Path, kind: PrivateFile) -> std::io::Result<File> {
    private_file_options(kind).open(path)
}

fn private_file_options(kind: PrivateFile) -> OpenOptions {
    let mut options = OpenOptions::new();
    match kind {
        PrivateFile::Temp => options.write(true).create_new(true),
        PrivateFile::DownloadPart => options.read(true).write(true).create_new(true),
        PrivateFile::AppendLog => options
            .read(true)
            .append(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK),
        PrivateFile::NewNoFollow => options
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW),
    };
    options.mode(PRIVATE_FILE_MODE);
    options
}

/// Sets what `flags` ask for on `options` (a read-only open), in one go.
/// macOS: `O_NOFOLLOW`, `O_NONBLOCK` and `O_NOCTTY` as asked, set with a
/// single `custom_flags` (a second call would replace, not add).
pub fn apply_open_flags(options: &mut OpenOptions, flags: OpenFlags) -> &mut OpenOptions {
    let mut bits = 0;
    if flags.no_follow {
        bits |= libc::O_NOFOLLOW;
    }
    if flags.no_block {
        bits |= libc::O_NONBLOCK;
    }
    if flags.no_ctty {
        bits |= libc::O_NOCTTY;
    }
    options.custom_flags(bits)
}

/// Checks a file just opened with `flags`, for what the open itself could
/// not refuse. macOS: nothing to check (`O_NOFOLLOW` already refused a
/// symlink); no system call.
pub fn check_opened(_file: &File, _flags: OpenFlags) -> std::io::Result<()> {
    Ok(())
}

/// True when an open with [`OpenFlags::no_follow`] (or a
/// [`create_private_file`] that refuses symlinks) failed because the path is
/// a symlink. macOS: `ELOOP`.
pub fn is_symlink_refusal(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

/// A file's permissions were narrowed to its owner; shown after its path in
/// the log.
pub struct Tightened {
    from: u32,
}

impl std::fmt::Display for Tightened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "was mode {:o}; tightened to {PRIVATE_FILE_MODE:o}",
            self.from
        )
    }
}

/// Narrows an open file to its owner if anyone else may use it (for
/// example a file someone made by hand). `metadata` is the file's, read by
/// the caller. macOS: a mode wider than `0600` is set to `0600`.
pub fn tighten_file(file: &File, metadata: &Metadata) -> std::io::Result<Option<Tightened>> {
    let mode = metadata.permissions().mode() & PERMISSION_BITS;
    if mode & !PRIVATE_FILE_MODE == 0 {
        return Ok(None);
    }
    file.set_permissions(Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(Some(Tightened { from: mode }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind opens exactly as its caller did before it moved here
    /// (466bb98): same access, create mode, mode and custom flags.
    #[test]
    fn private_files_open_with_the_callers_former_options() {
        let expected = [
            (
                PrivateFile::Temp,
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .clone(),
            ),
            (
                PrivateFile::DownloadPart,
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .clone(),
            ),
            (
                PrivateFile::AppendLog,
                OpenOptions::new()
                    .read(true)
                    .append(true)
                    .create(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .clone(),
            ),
            (
                PrivateFile::NewNoFollow,
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .clone(),
            ),
        ];
        for (kind, options) in expected {
            assert_eq!(
                format!("{:?}", private_file_options(kind)),
                format!("{options:?}"),
                "{kind:?}"
            );
        }
    }

    /// A fresh folder under the system temp dir, removed on drop.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "nogoji-platform-fs-test-{name}-{}",
                std::process::id()
            ));
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("clean old test dir");
            }
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // Best effort; a leftover temp dir is harmless.
            let _ignored = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Only a folder counts: a link to an owner-only regular file is
    /// refused (`download::job` then stops with an unsafe-folder error),
    /// while a link to an owner-only folder is followed and accepted.
    #[test]
    fn a_link_to_a_regular_file_is_not_a_private_folder() {
        let dir = Scratch::new("folder-check");
        let own = dir.0.join("own");
        std::fs::create_dir(&own).expect("mkdir");
        std::fs::set_permissions(&own, Permissions::from_mode(0o700)).expect("chmod");
        let file = dir.0.join("file");
        std::fs::write(&file, b"x").expect("write");
        std::fs::set_permissions(&file, Permissions::from_mode(0o600)).expect("chmod");
        let to_file = dir.0.join("models-file");
        std::os::unix::fs::symlink(&file, &to_file).expect("link");
        let to_folder = dir.0.join("models-folder");
        std::os::unix::fs::symlink(&own, &to_folder).expect("link");

        assert!(folder_is_private(&own).expect("look"));
        assert!(folder_is_private(&to_folder).expect("look"));
        assert!(!folder_is_private(&file).expect("look"));
        assert!(!folder_is_private(&to_file).expect("look"));
        assert!(folder_is_private(&dir.0.join("missing")).is_err());
    }

    /// A folder someone else owns is refused even when no one else may
    /// write to it: `/` is root's, mode 755.
    #[test]
    fn a_folder_owned_by_someone_else_is_not_private() {
        // SAFETY: geteuid has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            // Running as root: `/` is the runner's own; nothing to show.
            return;
        }
        let root = Path::new("/");
        let metadata = std::fs::metadata(root).expect("stat /");
        assert_eq!(metadata.mode() & GROUP_OTHER_WRITE, 0, "/ is not 755");
        assert!(!folder_is_private(root).expect("look"));
    }

    /// The log line stays `<path> was mode 644; tightened to 600`, as it was
    /// when fsutil wrote it.
    #[test]
    fn a_tightened_file_is_described_in_octal() {
        assert_eq!(
            Tightened { from: 0o644 }.to_string(),
            "was mode 644; tightened to 600"
        );
    }
}
