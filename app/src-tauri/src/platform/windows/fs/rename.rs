//! Renaming a file through the handle it is held open with, so the file
//! that moves is the one the caller wrote and checked, whatever happens to
//! the name meanwhile.

use std::ffi::{c_void, OsStr, OsString};
use std::fs::File;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FileRenameInfo, FileRenameInfoEx, GetFinalPathNameByHandleW, SetFileInformationByHandle,
    FILE_INFO_BY_HANDLE_CLASS, FILE_NAME_NORMALIZED, FILE_RENAME_INFO, FILE_RENAME_INFO_0,
};

use super::security::{handle, wide_path, Win32Io};

/// `FILE_RENAME_FLAG_REPLACE_IF_EXISTS` and
/// `FILE_RENAME_FLAG_POSIX_SEMANTICS` (winbase.h; not in the `windows`
/// crate's FileSystem module). POSIX semantics replace a target that
/// someone holds open, as a rename does on macOS.
const REPLACE_IF_EXISTS: u32 = 0x1;
const POSIX_SEMANTICS: u32 = 0x2;
/// What `FileRenameInfoEx` fails with where the volume or the Windows
/// version does not offer it; the plain `FileRenameInfo` is used then.
const NO_RENAME_EX_ERRORS: [u32; 2] = [ERROR_INVALID_PARAMETER.0, ERROR_NOT_SUPPORTED.0];
/// First buffer size for `GetFinalPathNameByHandleW`, in UTF-16 units; it
/// grows once if the path is longer.
const FINAL_PATH_START_LEN: usize = 512;

/// Renames `file` (open with `DELETE` access), named `from`, to `to` in the
/// same folder, over a file already there; a `to` in another folder is
/// refused. The new name goes in whole (`\\?\` and absolute, as
/// [`wide_path`] makes it), with no root folder: `SetFileInformationByHandle`
/// reads a bare file name against the process's current folder, not the
/// file's own. The handle decides which file moves; `from` only names its
/// folder.
pub fn rename_open(file: &File, from: &Path, to: &Path) -> std::io::Result<()> {
    if to.file_name().is_none() || from.parent() != to.parent() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "rename_open renames to a file name within one folder",
        ));
    }
    let file_name = to.file_name().ok_or_else(not_moved)?;
    let folder = held_folder(file, to)?;
    let name: Vec<u16> = wide_path(to)?.to_vec();
    let flags = REPLACE_IF_EXISTS | POSIX_SEMANTICS;
    match set_rename(handle(file), FileRenameInfoEx, flags, &name) {
        Err(error)
            if error
                .raw_os_error()
                .is_some_and(|code| NO_RENAME_EX_ERRORS.contains(&(code as u32))) =>
        {
            // `ReplaceIfExists = TRUE` in the older layout.
            set_rename(handle(file), FileRenameInfo, REPLACE_IF_EXISTS, &name)?;
        }
        result => result?,
    }
    check_moved(file, &folder, file_name)
}

/// One `SetFileInformationByHandle` with a `FILE_RENAME_INFO` holding
/// `flags` (or, for `FileRenameInfo`, `ReplaceIfExists` in the same place)
/// and the new name (`\\?\` and absolute).
pub(super) fn set_rename(
    target: HANDLE,
    class: FILE_INFO_BY_HANDLE_CLASS,
    flags: u32,
    name: &[u16],
) -> std::io::Result<()> {
    let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = std::mem::size_of_val(name);
    let size = size_of::<FILE_RENAME_INFO>() + name_bytes;
    // u64s: aligned for FILE_RENAME_INFO; zeroed, so the name ends in NUL.
    let mut buffer = vec![0u64; size.div_ceil(size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `buffer` is aligned for and larger than FILE_RENAME_INFO plus
    // the name, so every write below stays inside it.
    unsafe {
        info.write(FILE_RENAME_INFO {
            Anonymous: FILE_RENAME_INFO_0 { Flags: flags },
            RootDirectory: HANDLE::default(),
            FileNameLength: u32::try_from(name_bytes).map_err(|_| too_long())?,
            FileName: [0],
        });
        let name_start = buffer
            .as_mut_ptr()
            .cast::<u8>()
            .add(name_offset)
            .cast::<u16>();
        std::ptr::copy_nonoverlapping(name.as_ptr(), name_start, name.len());
    }
    let size = u32::try_from(size).map_err(|_| too_long())?;
    // SAFETY: the buffer holds a complete FILE_RENAME_INFO of `size` bytes
    // and outlives the call; the handle is open.
    unsafe {
        SetFileInformationByHandle(target, class, buffer.as_ptr().cast::<c_void>(), size).io()
    }
}

fn too_long() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, "file name too long")
}

/// The folder the held file is in, read from its handle before the
/// rename, and refused unless `to`'s folder (resolved now) is that same
/// folder. The check after the rename compares with this folder, so a
/// folder link swapped in meanwhile cannot make both sides agree.
fn held_folder(file: &File, to: &Path) -> std::io::Result<PathBuf> {
    let before = final_path(handle(file))?;
    let real = before.parent().ok_or_else(not_moved)?.to_path_buf();
    let folder = to
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if same_path(&real, &std::fs::canonicalize(folder)?) {
        Ok(real)
    } else {
        Err(std::io::Error::other(
            "the held file is not in the destination's folder",
        ))
    }
}

/// Fails unless the file `file` holds is now `name` in `folder` (its real
/// path, from [`held_folder`]). Catches a rename that reported success but
/// moved the file elsewhere.
pub(super) fn check_moved(file: &File, folder: &Path, name: &OsStr) -> std::io::Result<()> {
    let now = final_path(handle(file))?;
    if same_path(&now, &folder.join(name)) {
        Ok(())
    } else {
        Err(not_moved())
    }
}

/// The handle's file as `\\?\` + DOS path, normalized (the form
/// `std::fs::canonicalize` gives).
fn final_path(file: HANDLE) -> std::io::Result<PathBuf> {
    let mut buffer = vec![0u16; FINAL_PATH_START_LEN];
    loop {
        // SAFETY: the buffer is writable for its length; the handle is open.
        let len = unsafe { GetFinalPathNameByHandleW(file, &mut buffer, FILE_NAME_NORMALIZED) };
        let len = len as usize;
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if len < buffer.len() {
            buffer.truncate(len);
            return Ok(PathBuf::from(OsString::from_wide(&buffer)));
        }
        // Too small: `len` is the size needed, with the NUL.
        buffer = vec![0u16; len];
    }
}

/// Paths compared as NTFS compares names: exactly, or else ignoring case.
fn same_path(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn not_moved() -> std::io::Error {
    std::io::Error::other("the renamed file is not at the destination")
}
