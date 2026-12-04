//! File-system calls whose meaning depends on the OS (see the macOS module
//! for the contract). Windows:
//!
//! - **Owner-only** means a file or folder the user owns, with a
//!   *protected* DACL (nothing inherited from the parent folder) that allows
//!   only the user, SYSTEM and Administrators. Files and folders get it from
//!   the moment they are created (`CreateFileW` / `CreateDirectoryW` with a
//!   security descriptor), and a DACL is only ever changed through an open
//!   handle, never by path. Something another account owns is refused, not
//!   narrowed: its owner could open it up again at any time.
//! - **Links**: a reparse point whose tag is a *name surrogate* (a symlink,
//!   a junction or a mount point) counts as a link and is refused where
//!   macOS refuses a symlink. Other reparse points (OneDrive placeholders,
//!   for example) are ordinary files: see [`is_link_tag`].
//! - **Which file**: the volume serial number and the 128-bit file id
//!   (`FileIdInfo`), and `FILE_BASIC_INFO.ChangeTime`, which moves on every
//!   write, rename and DACL change (in steps of the system clock, about
//!   15.6 ms; a process with write access may also set it back, so it tells
//!   edits apart but proves nothing). Only NTFS and ReFS keep file ids
//!   stable; on other volumes the identity calls fail with
//!   `ErrorKind::Unsupported`, so the callers fail once instead of treating
//!   every look as a change.
//! - **Paths** given to a Win32 call directly get the `\\?\` prefix, as std
//!   does, so a path longer than `MAX_PATH` works.
//! - `SeBackupPrivilege` is never enabled: `FILE_FLAG_BACKUP_SEMANTICS` is
//!   only there so that a folder can be opened at all.

mod security;
#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::fs::{File, Metadata, OpenOptions};
use std::mem::size_of;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::FromRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INVALID_FUNCTION,
    ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FileAttributeTagInfo, FileBasicInfo, FileIdInfo,
    FlushFileBuffers, GetDiskFreeSpaceExW, GetFileAttributesW, GetFileInformationByHandleEx,
    GetVolumeInformationByHandleW, ReOpenFile, CREATE_NEW, DELETE, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_CREATION_DISPOSITION, FILE_DELETE_CHILD,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, INVALID_FILE_ATTRIBUTES, OPEN_ALWAYS,
    READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};

use self::security::{
    handle, io_error, wide_path, Inherit, PrivateDescriptor, Security, UserSid, Win32Io,
};
use crate::platform::{LinkMode, OpenFlags, PrivateFile};

/// `MAXIMUM_ALLOWED` (in `Win32_System_SystemServices`, a feature not
/// otherwise needed): an ACE may hold it and it means "whatever is allowed".
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;

/// Access rights that let someone change a file or a folder's content,
/// attributes or permissions (a folder: add or delete entries). Generic
/// rights are included because an ACE may still hold them unmapped.
const WRITE_RIGHTS: u32 = FILE_WRITE_DATA.0 // a folder: FILE_ADD_FILE
    | FILE_APPEND_DATA.0 // a folder: FILE_ADD_SUBDIRECTORY
    | FILE_WRITE_EA.0
    | FILE_DELETE_CHILD.0
    | FILE_WRITE_ATTRIBUTES.0
    | DELETE.0
    | WRITE_DAC.0
    | WRITE_OWNER.0
    | MAXIMUM_ALLOWED
    | GENERIC_ALL.0
    | GENERIC_WRITE.0;

/// Bit 29 of a reparse tag: the reparse point names another file or folder
/// (`IsReparseTagNameSurrogate`).
const NAME_SURROGATE_BIT: u32 = 0x2000_0000;

/// File systems whose file ids stay the same for the life of a file.
const STABLE_ID_FILE_SYSTEMS: [&str; 2] = ["NTFS", "ReFS"];
/// Longest file-system name `GetVolumeInformationByHandleW` returns
/// (`MAX_PATH + 1`).
const FS_NAME_LEN: usize = 261;
/// What `FileIdInfo` fails with where a volume (an old SMB share, say) has
/// no 128-bit file ids.
const NO_FILE_ID_ERRORS: [u32; 3] = [
    ERROR_INVALID_PARAMETER.0,
    ERROR_NOT_SUPPORTED.0,
    ERROR_INVALID_FUNCTION.0,
];

/// Which file on which volume: the volume serial number and the file id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileKey {
    volume: u64,
    file_id: u128,
}

/// `FILE_BASIC_INFO.ChangeTime`: moves on every write, rename and DACL
/// change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeStamp {
    /// In 100 ns units, as Windows reports it: sub-second changes count.
    change_time: i64,
}

/// 100 ns units per second and nanoseconds per 100 ns unit.
#[cfg(test)]
const TICKS_PER_SECOND: i64 = 10_000_000;
#[cfg(test)]
const NANOS_PER_TICK: i64 = 100;

/// What tells one version of a file from another, beyond its size and
/// modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub key: FileKey,
    pub changed: ChangeStamp,
}

impl FileIdentity {
    /// A made-up identity for tests of the decisions built on it.
    #[cfg(test)]
    pub fn for_test(device: u64, inode: u64, changed: (i64, i64)) -> Self {
        Self {
            key: FileKey {
                volume: device,
                file_id: u128::from(inode),
            },
            changed: ChangeStamp {
                // Rounded up, so any sub-second part stays a change;
                // saturating, so no test value can overflow.
                change_time: changed
                    .0
                    .saturating_mul(TICKS_PER_SECOND)
                    .saturating_add(changed.1.saturating_add(NANOS_PER_TICK - 1) / NANOS_PER_TICK),
            },
        }
    }

    /// Reads the identity from an open handle. Fails with
    /// `ErrorKind::Unsupported` on a volume whose file ids are not stable.
    fn of(file: &File) -> std::io::Result<Self> {
        let file_system = file_system_name(file)?;
        if !STABLE_ID_FILE_SYSTEMS.contains(&file_system.as_str()) {
            return Err(unstable_identity());
        }
        let id: FILE_ID_INFO = info_by_handle(file, FileIdInfo).map_err(|error| {
            let code = error.raw_os_error().map(|code| code as u32);
            if code.is_some_and(|code| NO_FILE_ID_ERRORS.contains(&code)) {
                unstable_identity()
            } else {
                error
            }
        })?;
        let file_id = u128::from_le_bytes(id.FileId.Identifier);
        if file_id == 0 {
            return Err(unstable_identity());
        }
        let basic: FILE_BASIC_INFO = info_by_handle(file, FileBasicInfo)?;
        Ok(Self {
            key: FileKey {
                volume: id.VolumeSerialNumber,
                file_id,
            },
            changed: ChangeStamp {
                change_time: basic.ChangeTime,
            },
        })
    }
}

fn unstable_identity() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "file ids on this volume are not stable (only NTFS and ReFS keep them)",
    )
}

/// One `GetFileInformationByHandleEx` call for the fixed-size class `T`.
fn info_by_handle<T: Default>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> std::io::Result<T> {
    let mut info = T::default();
    // SAFETY: `info` is a writable `T`, and `class` is the class whose
    // buffer is a `T` (each caller pairs them); the handle is open.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            class,
            (&raw mut info).cast::<c_void>(),
            size_of::<T>() as u32,
        )
        .io()?;
    }
    Ok(info)
}

fn file_system_name(file: &File) -> std::io::Result<String> {
    let mut name = [0u16; FS_NAME_LEN];
    // SAFETY: the handle is open and the buffer is writable for its length.
    unsafe {
        GetVolumeInformationByHandleW(handle(file), None, None, None, None, Some(&mut name))
            .io()?;
    }
    let len = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..len]))
}

/// The identity of an open file. Windows: read from the handle
/// (`metadata` is for OSes that have it there).
pub fn opened_identity(file: &File, _metadata: &Metadata) -> std::io::Result<FileIdentity> {
    FileIdentity::of(file)
}

/// Looks at `path` once and returns its metadata with its identity.
/// Windows: one open for attributes only (any sharing mode, a folder too),
/// not following a link for [`LinkMode::NoFollow`].
pub fn path_identity(path: &Path, links: LinkMode) -> std::io::Result<(Metadata, FileIdentity)> {
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if links == LinkMode::NoFollow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(share_all().0)
        .custom_flags(flags.0)
        .open(path)?;
    let metadata = file.metadata()?;
    let identity = FileIdentity::of(&file)?;
    Ok((metadata, identity))
}

fn share_all() -> FILE_SHARE_MODE {
    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
}

/// True when `folder` (a link followed) is a folder the user owns and only
/// the user, SYSTEM and Administrators may write to or may give to what is
/// made inside it later; `Err` when it or its security information cannot
/// be read. One open; owner and DACL come from that handle.
pub fn folder_is_private(folder: &Path) -> std::io::Result<bool> {
    let file = OpenOptions::new()
        .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
        .share_mode(share_all().0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(folder)?;
    if !file.metadata()?.is_dir() {
        return Ok(false);
    }
    let security = Security::of(&file)?;
    let user = UserSid::current()?;
    if !security.owned_by(user) {
        return Ok(false);
    }
    Ok(security.others(user, WRITE_RIGHTS)?.is_empty())
}

/// Bytes the user may still write on the volume of `path`
/// (`GetDiskFreeSpaceExW`, quotas applied). `path` must exist.
pub fn free_space(path: &Path) -> std::io::Result<u64> {
    let path = wide_path(path)?;
    let mut available = 0u64;
    // SAFETY: the path string outlives the call and `available` is writable.
    unsafe { GetDiskFreeSpaceExW(&path, Some(&raw mut available), None, None).io()? };
    Ok(available)
}

/// Makes renames inside `folder` durable: `FlushFileBuffers` on the folder,
/// which needs it opened for writing.
pub fn sync_dir(folder: &Path) -> std::io::Result<()> {
    let folder = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(folder)?;
    // SAFETY: the handle is open for writing.
    unsafe { FlushFileBuffers(handle(&folder)).io()? };
    Ok(())
}

/// Creates `path` (and missing parents) owner-only for the new folders. An
/// existing folder keeps its DACL.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    if is_existing_dir(path) {
        return Ok(());
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        create_private_dir(parent)?;
    }
    let wide = wide_path(path)?;
    let descriptor = PrivateDescriptor::new(Inherit::ToChildren)?;
    let attributes = descriptor.attributes();
    // SAFETY: the path string and the attributes (and the descriptor they
    // point at) outlive the call.
    match unsafe { CreateDirectoryW(&wide, Some(&raw const attributes)) } {
        Ok(()) => Ok(()),
        // Made by someone else meanwhile: like `DirBuilder::recursive`.
        Err(error)
            if error.code() == ERROR_ALREADY_EXISTS.to_hresult() && is_existing_dir(path) =>
        {
            Ok(())
        }
        Err(error) => Err(io_error(error)),
    }
}

/// True when `path` names a folder (or a link to one). Read from the parent
/// folder's listing (`GetFileAttributesW`), so a folder whose own DACL shuts
/// the user out still counts, as `stat` does on macOS.
fn is_existing_dir(path: &Path) -> bool {
    let Ok(wide) = wide_path(path) else {
        return false;
    };
    // SAFETY: the path string outlives the call.
    let attributes = unsafe { GetFileAttributesW(&wide) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

/// Narrows an existing folder to its owner: a protected owner-only DACL,
/// set through a handle to the folder itself. A link there is refused, and
/// so is a folder another account owns. `SetSecurityInfo` passes the new
/// entries on to what is inside, in place of what it inherited.
pub fn restrict_dir(path: &Path) -> std::io::Result<()> {
    // FILE_READ_ATTRIBUTES is added by CreateFileW itself; asking for it
    // here would fail on a folder whose DACL shuts the user out.
    let folder = OpenOptions::new()
        .access_mode((READ_CONTROL | WRITE_DAC).0)
        .share_mode(share_all().0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)?;
    if is_link(&folder)? {
        return Err(link_refusal());
    }
    owned_security(&folder)?;
    PrivateDescriptor::new(Inherit::ToChildren)?.apply(handle(&folder))
}

/// The owner and DACL of an open file or folder the user owns;
/// `PermissionDenied` when another account owns it.
fn owned_security(file: &File) -> std::io::Result<Security> {
    let security = Security::of(file)?;
    if security.owned_by(UserSid::current()?) {
        Ok(security)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "owned by another account; not made private",
        ))
    }
}

/// How each kind opens: access and whether it must be new. Every kind
/// opens a link at the path as itself (`FILE_FLAG_OPEN_REPARSE_POINT`), so
/// a planted link is never followed: the new kinds then fail, and
/// `AppendLog` refuses it as a link.
///
/// | kind | access | create |
/// |---|---|---|
/// | `Temp` | write | new |
/// | `DownloadPart` | read, write | new |
/// | `AppendLog` | read, append | if missing |
/// | `NewNoFollow` | write | new |
///
/// Every kind shares read, write and delete: the common code renames the
/// temp and `.part` files by path, the `.part` file while it is open.
struct Open {
    access: u32,
    disposition: FILE_CREATION_DISPOSITION,
}

impl Open {
    fn of(kind: PrivateFile) -> Self {
        // Like std's `append(true)`: write without FILE_WRITE_DATA, so every
        // write lands at the end.
        let append = FILE_GENERIC_WRITE.0 & !FILE_WRITE_DATA.0;
        let (access, disposition) = match kind {
            PrivateFile::Temp | PrivateFile::NewNoFollow => (GENERIC_WRITE.0, CREATE_NEW),
            PrivateFile::DownloadPart => (GENERIC_READ.0 | GENERIC_WRITE.0, CREATE_NEW),
            PrivateFile::AppendLog => (FILE_GENERIC_READ.0 | append, OPEN_ALWAYS),
        };
        Self {
            access,
            disposition,
        }
    }
}

/// Creates (or for [`PrivateFile::AppendLog`], opens) the owner-only file
/// `kind` names, owner-only from the first moment. See [`Open`].
pub fn create_private_file(path: &Path, kind: PrivateFile) -> std::io::Result<File> {
    let open = Open::of(kind);
    let wide = wide_path(path)?;
    let descriptor = PrivateDescriptor::new(Inherit::No)?;
    let attributes = descriptor.attributes();
    let flags: FILE_FLAGS_AND_ATTRIBUTES = FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT;
    // SAFETY: the path string and the attributes (and the descriptor they
    // point at) outlive the call. The returned handle is owned by `File`.
    let created = unsafe {
        CreateFileW(
            &wide,
            open.access,
            share_all(),
            Some(&raw const attributes),
            open.disposition,
            flags,
            None,
        )
    };
    let file = match created {
        // SAFETY: a fresh handle that nothing else owns.
        Ok(raw) => unsafe { File::from_raw_handle(raw.0) },
        Err(error) if kind == PrivateFile::AppendLog => {
            return Err(append_open_error(path, io_error(error)))
        }
        Err(error) => return Err(io_error(error)),
    };
    if kind == PrivateFile::AppendLog && is_link(&file)? {
        return Err(link_refusal());
    }
    Ok(file)
}

/// A link to a folder cannot be opened as a file at all (access denied):
/// look at what is there, so it is refused as a link, as on macOS.
fn append_open_error(path: &Path, error: std::io::Error) -> std::io::Error {
    if error.raw_os_error() != Some(ERROR_ACCESS_DENIED.0 as i32) {
        return error;
    }
    let looked = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(share_all().0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path);
    // If even that look fails, the open's own error is the one to report.
    match looked.and_then(|file| is_link(&file)) {
        Ok(true) => link_refusal(),
        _ => error,
    }
}

/// Sets what `flags` ask for on `options` (a read-only open), in one go:
/// `FILE_FLAG_BACKUP_SEMANTICS` always (so a folder opens and the caller
/// sees it is not a file, as on macOS), and `FILE_FLAG_OPEN_REPARSE_POINT`
/// for `no_follow`, which [`check_opened`] completes. `no_block` and
/// `no_ctty` mean nothing on Windows.
pub fn apply_open_flags(options: &mut OpenOptions, flags: OpenFlags) -> &mut OpenOptions {
    let mut bits = FILE_FLAG_BACKUP_SEMANTICS;
    if flags.no_follow {
        bits |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    options.custom_flags(bits.0)
}

/// Checks a file just opened with `flags`: with `no_follow`, a link opened
/// as itself is refused with an error [`is_symlink_refusal`] recognises.
pub fn check_opened(file: &File, flags: OpenFlags) -> std::io::Result<()> {
    if flags.no_follow && is_link(file)? {
        return Err(link_refusal());
    }
    Ok(())
}

/// True when the reparse tag names another file or folder: a symlink, a
/// junction or a mount point. These are refused like a symlink on macOS.
/// Every other reparse point is an ordinary file to nogoji: OneDrive
/// placeholders (tag `0x9000_x01A`), deduplicated files and the like.
pub fn is_link_tag(tag: u32) -> bool {
    tag & NAME_SURROGATE_BIT != 0
}

fn is_link(file: &File) -> std::io::Result<bool> {
    let info: FILE_ATTRIBUTE_TAG_INFO = info_by_handle(file, FileAttributeTagInfo)?;
    Ok(info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && is_link_tag(info.ReparseTag))
}

/// The error a refused link turns into.
#[derive(Debug)]
struct LinkRefused;

impl std::fmt::Display for LinkRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the path is a symlink, junction or mount point; it is not followed")
    }
}

impl std::error::Error for LinkRefused {}

fn link_refusal() -> std::io::Error {
    std::io::Error::other(LinkRefused)
}

/// True when an open failed because the path is a link (see
/// [`check_opened`] and [`create_private_file`]).
pub fn is_symlink_refusal(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<LinkRefused>())
}

/// A file's DACL was narrowed to its owner; shown after its path in the
/// log. Holds the SIDs (never names) that had access, and whether the DACL
/// took entries from its folder.
pub struct Tightened {
    others: Vec<String>,
    inherited: bool,
}

impl std::fmt::Display for Tightened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.others.is_empty() {
            f.write_str("took its DACL from its folder; made owner-only on its own")
        } else {
            let from_folder = if self.inherited {
                " (some from its folder)"
            } else {
                ""
            };
            write!(
                f,
                "was open to {}{from_folder}; tightened to owner only",
                self.others.join(", ")
            )
        }
    }
}

/// Narrows an open file to its owner if anyone besides the user, SYSTEM and
/// Administrators may use it, or if its DACL still takes entries from its
/// folder. The new DACL is set through a second handle to the same file
/// (`ReOpenFile` with `WRITE_DAC`), never by path. A file another account
/// owns is refused with `PermissionDenied`.
pub fn tighten_file(file: &File, _metadata: &Metadata) -> std::io::Result<Option<Tightened>> {
    let security = owned_security(file)?;
    let others = security.others(UserSid::current()?, u32::MAX)?;
    let inherited = !security.is_protected()?;
    if others.is_empty() && !inherited {
        return Ok(None);
    }
    // SAFETY: the original handle is open; the new one is closed below.
    let writable = unsafe {
        ReOpenFile(
            handle(file),
            (READ_CONTROL | WRITE_DAC).0,
            share_all(),
            FILE_FLAG_OPEN_REPARSE_POINT,
        )
        .io()?
    };
    let result = PrivateDescriptor::new(Inherit::No).and_then(|private| private.apply(writable));
    // SAFETY: `writable` came from ReOpenFile and is closed only here.
    unsafe { CloseHandle(writable).io()? };
    result.map(|()| Some(Tightened { others, inherited }))
}
