//! Which file a handle names, and which version of it: the volume serial
//! number and the 128-bit file id (`FileIdInfo`), and
//! `FILE_BASIC_INFO.ChangeTime`.

use std::ffi::c_void;
use std::fs::File;
use std::mem::size_of;

use windows::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
};
use windows::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
    GetVolumeInformationByHandleW, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_ID_INFO,
    FILE_INFO_BY_HANDLE_CLASS,
};

use super::security::{handle, Win32Io};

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

/// 100 ns units per second and nanoseconds per 100 ns unit.
#[cfg(test)]
const TICKS_PER_SECOND: i64 = 10_000_000;
#[cfg(test)]
const NANOS_PER_TICK: i64 = 100;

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
    pub(super) fn of(file: &File) -> std::io::Result<Self> {
        let file_system = file_system_name(file)?;
        if !STABLE_ID_FILE_SYSTEMS.contains(&file_system.as_str()) {
            return Err(unstable_identity());
        }
        let id: FILE_ID_INFO = info_by_handle(file).map_err(|error| {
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
        let basic: FILE_BASIC_INFO = info_by_handle(file)?;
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

/// A fixed-size `GetFileInformationByHandleEx` buffer and the class that
/// fills it, so a call can only pair the two correctly.
pub(super) trait InfoClass: Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
}

impl InfoClass for FILE_ID_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
}

impl InfoClass for FILE_BASIC_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
}

impl InfoClass for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
}

/// One `GetFileInformationByHandleEx` call for `T`'s class.
pub(super) fn info_by_handle<T: InfoClass>(file: &File) -> std::io::Result<T> {
    let mut info = T::default();
    // SAFETY: `info` is a writable `T`, and `T::CLASS` is the class whose
    // buffer is a `T` (see `InfoClass`); the handle is open.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            T::CLASS,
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
