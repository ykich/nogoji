//! File-system calls whose meaning depends on the OS (see the macOS module
//! for the contract). Windows:
//!
//! - **Owner-only** means a file or folder the user owns, with a
//!   *protected* DACL (nothing inherited from the parent folder) that allows
//!   only the user, SYSTEM and Administrators. Files and folders get it from
//!   the moment they are created (`CreateFileW` / `CreateDirectoryW` with a
//!   security descriptor), and a DACL is only ever changed through an open
//!   handle, never by path, and only on that one file or folder: nothing is
//!   passed down to what is already inside (`SetKernelObjectSecurity`, not
//!   `SetSecurityInfo`, which would rewrite the whole tree). Something
//!   another account owns is refused, not narrowed: its owner could open it
//!   up again at any time.
//! - **Links**: a reparse point whose tag is a *name surrogate* (a symlink,
//!   a junction or a mount point) counts as a link and is refused where
//!   macOS refuses a symlink. Other reparse points (OneDrive placeholders,
//!   WOF-compressed files, for example) are ordinary files: see
//!   [`is_link_tag`].
//! - **Which file**: see [`identity`]. Only NTFS and ReFS keep file ids
//!   stable; on other volumes the identity calls fail with
//!   `ErrorKind::Unsupported`, so the callers fail once instead of treating
//!   every look as a change. `ChangeTime` moves in steps of the system clock
//!   (about 15.6 ms), and a process with write access may set it back, so
//!   it tells edits apart but proves nothing.
//! - **Paths** given to a Win32 call directly get the `\\?\` prefix, as std
//!   does, so a path longer than `MAX_PATH` works.
//! - **Every open** asks for `SECURITY_IDENTIFICATION`, so a path that turns
//!   out to be a named pipe cannot act as the user.
//! - `SeBackupPrivilege` is never enabled: `FILE_FLAG_BACKUP_SEMANTICS` is
//!   only there so that a folder can be opened at all.

mod identity;
mod rename;
mod security;
#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;

use std::fs::{File, Metadata, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FlushFileBuffers, GetDiskFreeSpaceExW, GetFileAttributesW,
    ReOpenFile, CREATE_NEW, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_CREATION_DISPOSITION, FILE_DELETE_CHILD, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
    INVALID_FILE_ATTRIBUTES, OPEN_ALWAYS, READ_CONTROL, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, WRITE_DAC, WRITE_OWNER,
};

use self::identity::info_by_handle;
pub use self::identity::FileIdentity;
pub use self::rename::rename_open;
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

/// Rights on a folder that let someone delete or rename what is in it
/// (`FILE_DELETE_CHILD`), or give themselves that right.
const TAKEOVER_RIGHTS: u32 =
    FILE_DELETE_CHILD.0 | WRITE_DAC.0 | WRITE_OWNER.0 | MAXIMUM_ALLOWED | GENERIC_ALL.0;

/// Bit 29 of a reparse tag: the reparse point names another file or folder
/// (`IsReparseTagNameSurrogate`).
const NAME_SURROGATE_BIT: u32 = 0x2000_0000;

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
    let file = open_options(FILE_READ_ATTRIBUTES.0, flags).open(path)?;
    let metadata = file.metadata()?;
    let identity = FileIdentity::of(&file)?;
    Ok((metadata, identity))
}

/// An open for `access` with `flags`, sharing everything, at the
/// identification impersonation level.
fn open_options(access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .access_mode(access)
        .share_mode(share_all().0)
        .custom_flags(flags.0)
        .security_qos_flags(SECURITY_IDENTIFICATION.0);
    options
}

fn share_all() -> FILE_SHARE_MODE {
    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
}

/// True when `folder` (a link followed) is a folder the user owns and only
/// the user, SYSTEM and Administrators may write to or may give to what is
/// made inside it later; `Err` when it or its security information cannot
/// be read. One open; owner and DACL come from that handle.
pub fn folder_is_private(folder: &Path) -> std::io::Result<bool> {
    let file = open_options(
        (READ_CONTROL | FILE_READ_ATTRIBUTES).0,
        FILE_FLAG_BACKUP_SEMANTICS,
    )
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

/// True when only the user, SYSTEM and Administrators may change `path`
/// (a file or a folder): one of them owns it, and the DACL lets nobody
/// else write to it, delete it or change its permissions. False for a
/// reparse point (see [`plain_security`]). `Err` when its security
/// information cannot be read.
pub(super) fn only_trusted_can_change(path: &Path) -> std::io::Result<bool> {
    let Some(security) = plain_security(path)? else {
        return Ok(false);
    };
    let user = UserSid::current()?;
    Ok(security.owner_is_trusted(user) && security.others(user, WRITE_RIGHTS)?.is_empty())
}

/// True when nobody but the user, SYSTEM, Administrators and
/// TrustedInstaller can move or delete `folder` through the folders above
/// it (and so put another folder of that name in its place): none is a
/// reparse point, each is owned by one of them, and no entry that applies
/// to it gives anyone else `FILE_DELETE_CHILD` or a way to take the DACL,
/// nor `DELETE` except on the drive's root, which cannot be deleted.
/// Entries only handed down to new files and folders are not counted here
/// (the folder's own check sees what it inherited). `Err` when one cannot
/// be read.
pub(super) fn folders_above_are_kept(folder: &Path) -> std::io::Result<bool> {
    let user = UserSid::current()?;
    for above in folder.ancestors().skip(1) {
        let Some(security) = plain_security(above)? else {
            return Ok(false);
        };
        let rights = if above.parent().is_none() {
            TAKEOVER_RIGHTS
        } else {
            TAKEOVER_RIGHTS | DELETE.0
        };
        if !security.owner_is_trusted(user) || !security.others_here(user, rights)?.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The owner and DACL of `path` itself, opened without following a
/// reparse point; `None` when it is a link (a symlink, a junction or a
/// mount point: a name-surrogate tag, see [`is_link_tag`]), so a folder
/// swapped for one while it is checked is refused rather than followed.
/// Reparse points that send nowhere else (a WOF-compressed or
/// deduplicated file, a cloud-files placeholder) are read as they are.
fn plain_security(path: &Path) -> std::io::Result<Option<Security>> {
    let file = open_options(
        (READ_CONTROL | FILE_READ_ATTRIBUTES).0,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
    )
    .open(path)?;
    if is_link(&file)? {
        return Ok(None);
    }
    Security::of(&file).map(Some)
}

/// True when `process` (open with `PROCESS_QUERY_LIMITED_INFORMATION`)
/// runs as the same user as this process.
pub(super) fn runs_as_this_user(process: HANDLE) -> std::io::Result<bool> {
    Ok(UserSid::of_process(process)?.same_as(UserSid::current()?))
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
    let folder = open_options(FILE_GENERIC_WRITE.0, FILE_FLAG_BACKUP_SEMANTICS).open(folder)?;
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

/// True when `path` names a folder. A plain folder is read from its parent
/// folder's listing (`GetFileAttributesW`), so one whose own DACL shuts the
/// user out still counts, as `stat` does on macOS. A link counts only if
/// what it names is a folder (followed, as macOS's `create_dir_all` does):
/// a dangling junction is not a folder.
fn is_existing_dir(path: &Path) -> bool {
    let Ok(wide) = wide_path(path) else {
        return false;
    };
    // SAFETY: the path string outlives the call.
    let attributes = unsafe { GetFileAttributesW(&wide) };
    if attributes == INVALID_FILE_ATTRIBUTES || attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return false;
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        return true;
    }
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Narrows an existing folder to its owner: a protected owner-only DACL,
/// set through a handle to the folder itself. A link there is refused, and
/// so is a folder another account owns; a folder that is already
/// owner-only is not written at all. Only the folder's own DACL changes,
/// as only the folder's mode does on macOS: files and folders already
/// inside keep the DACL they have (what they inherited from it before
/// stays until something passes the folder's entries down again). Unlike
/// macOS, that does not shut them: Windows does not check traverse rights,
/// so someone who may read an existing file inside can still open it by its
/// full path. Callers that need an existing file private narrow it
/// themselves (`tighten_file`). What is made inside from now on inherits
/// the owner-only entries.
pub fn restrict_dir(path: &Path) -> std::io::Result<()> {
    // FILE_READ_ATTRIBUTES is added by CreateFileW itself; asking for it
    // here would fail on a folder whose DACL shuts the user out.
    let folder = open_options(
        (READ_CONTROL | WRITE_DAC).0,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
    )
    .open(path)?;
    if is_link(&folder)? {
        return Err(link_refusal());
    }
    let security = owned_security(&folder)?;
    if security.is_protected()? && security.others(UserSid::current()?, u32::MAX)?.is_empty() {
        return Ok(());
    }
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
/// | kind | access | sharing | create |
/// |---|---|---|---|
/// | `Temp` | write | read, write, delete | new |
/// | `DownloadPart` | read, write, delete | read | new |
/// | `AppendLog` | read, append | read, write, delete | if missing |
/// | `NewNoFollow` | write | read, write, delete | new |
///
/// `DownloadPart` is renamed through its handle ([`rename_open`], which
/// needs `DELETE`) and shares only reading, so nobody else can write to,
/// rename, replace or delete the `.part` file while it is open. The others
/// are closed before the common code renames or removes them by path.
struct Open {
    access: u32,
    share: FILE_SHARE_MODE,
    disposition: FILE_CREATION_DISPOSITION,
}

impl Open {
    fn of(kind: PrivateFile) -> Self {
        // Like std's `append(true)`: write without FILE_WRITE_DATA, so every
        // write lands at the end.
        let append = FILE_GENERIC_WRITE.0 & !FILE_WRITE_DATA.0;
        let (access, disposition) = match kind {
            PrivateFile::Temp | PrivateFile::NewNoFollow => (GENERIC_WRITE.0, CREATE_NEW),
            PrivateFile::DownloadPart => (GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0, CREATE_NEW),
            PrivateFile::AppendLog => (FILE_GENERIC_READ.0 | append, OPEN_ALWAYS),
        };
        let share = match kind {
            PrivateFile::DownloadPart => FILE_SHARE_READ,
            _ => share_all(),
        };
        Self {
            access,
            share,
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
    let flags = FILE_ATTRIBUTE_NORMAL
        | FILE_FLAG_OPEN_REPARSE_POINT
        | SECURITY_SQOS_PRESENT
        | SECURITY_IDENTIFICATION;
    // SAFETY: the path string and the attributes (and the descriptor they
    // point at) outlive the call.
    let created = unsafe {
        CreateFileW(
            &wide,
            open.access,
            open.share,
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
    let looked = open_options(
        FILE_READ_ATTRIBUTES.0,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
    )
    .open(path);
    // If even that look fails, the open's own error is the one to report.
    match looked.and_then(|file| is_link(&file)) {
        Ok(true) => link_refusal(),
        _ => error,
    }
}

/// Sets what `flags` ask for on `options` (a read-only open), in one go:
/// `FILE_FLAG_BACKUP_SEMANTICS` always (so a folder opens and the caller
/// sees it is not a file, as on macOS), `FILE_FLAG_OPEN_REPARSE_POINT` for
/// `no_follow`, which [`check_opened`] completes, and the identification
/// impersonation level. `no_block` and `no_ctty` mean nothing on Windows.
pub fn apply_open_flags(options: &mut OpenOptions, flags: OpenFlags) -> &mut OpenOptions {
    let mut bits = FILE_FLAG_BACKUP_SEMANTICS;
    if flags.no_follow {
        bits |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    options
        .custom_flags(bits.0)
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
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
/// junction or a mount point. These are refused like a symlink on macOS
/// (and are what std's `FileType::is_symlink` reports). Every other reparse
/// point is an ordinary file to nogoji: OneDrive placeholders (tag
/// `0x9000_x01A`), WOF-compressed and deduplicated files and the like.
/// An app execution alias (`IO_REPARSE_TAG_APPEXECLINK`, 0x8000_001B)
/// starts another program but is no name surrogate, so it counts as a
/// file too; Windows creates them only under `WindowsApps`, where an
/// installed nogoji.exe never is.
pub fn is_link_tag(tag: u32) -> bool {
    tag & NAME_SURROGATE_BIT != 0
}

fn is_link(file: &File) -> std::io::Result<bool> {
    let info: FILE_ATTRIBUTE_TAG_INFO = info_by_handle(file)?;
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
/// was not protected (so it could take entries from its folder).
pub struct Tightened {
    others: Vec<String>,
    unprotected: bool,
}

impl std::fmt::Display for Tightened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.others.is_empty(), self.unprotected) {
            (true, _) => f.write_str("its DACL was not protected; made owner-only on its own"),
            (false, false) => write!(
                f,
                "was open to {}; tightened to owner only",
                self.others.join(", ")
            ),
            (false, true) => write!(
                f,
                "was open to {} and its DACL was not protected; tightened to owner only",
                self.others.join(", ")
            ),
        }
    }
}

/// Narrows an open file to its owner if anyone besides the user, SYSTEM and
/// Administrators may use it, or if its DACL is not protected. The new DACL
/// is set through a second handle to the same file (`ReOpenFile` with
/// `WRITE_DAC`), never by path. A file another account owns is refused with
/// `PermissionDenied`.
pub fn tighten_file(file: &File, _metadata: &Metadata) -> std::io::Result<Option<Tightened>> {
    let security = owned_security(file)?;
    let others = security.others(UserSid::current()?, u32::MAX)?;
    let unprotected = !security.is_protected()?;
    if others.is_empty() && !unprotected {
        return Ok(None);
    }
    // ReOpenFile takes no SECURITY_* flags (it fails with "invalid
    // parameter"); it reopens the file object `file` already names.
    let flags = FILE_FLAG_OPEN_REPARSE_POINT;
    // SAFETY: the original handle is open; the new one is owned (and
    // closed) by `writable`.
    let writable = unsafe {
        let raw = ReOpenFile(
            handle(file),
            (READ_CONTROL | WRITE_DAC).0,
            share_all(),
            flags,
        )
        .io()?;
        OwnedHandle::from_raw_handle(raw.0)
    };
    PrivateDescriptor::new(Inherit::No)?.apply(HANDLE(writable.as_raw_handle()))?;
    Ok(Some(Tightened {
        others,
        unprotected,
    }))
}
