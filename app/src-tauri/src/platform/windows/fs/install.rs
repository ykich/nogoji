//! What the sign-in item's install rule asks of one path: can anyone but
//! the user, SYSTEM, Administrators and TrustedInstaller change it, or
//! does something else write to it (a sync service), or send it elsewhere
//! (a link)? Each path is opened without following a reparse point, and
//! owner, DACL, attributes and reparse tag come from that one handle.

use std::path::Path;

use windows::core::{HRESULT, HSTRING};
use windows::Win32::Foundation::{
    ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT, ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING,
    ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
};
use windows::Win32::Storage::CloudFilters::{
    CfGetSyncRootInfoByPath, CF_SYNC_ROOT_BASIC_INFO, CF_SYNC_ROOT_INFO_BASIC,
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
};

use super::identity::info_by_handle;
use super::security::{Security, UserSid};
use super::{open_options, TAKEOVER_RIGHTS, WRITE_RIGHTS};
use crate::log;

/// The cloud files tags, `IO_REPARSE_TAG_CLOUD` (0x9000_001A) and
/// `IO_REPARSE_TAG_CLOUD_1` to `_F` (0x9000_101A to 0x9000_F01A): bits
/// 12 to 15 number them.
const CLOUD_TAG: u32 = 0x9000_001A;
const CLOUD_TAG_MASK: u32 = 0xFFFF_0FFF;

/// Other tags whose content a sync or storage service supplies:
/// `IO_REPARSE_TAG_FILE_PLACEHOLDER` (OneDrive on Windows 8.1),
/// `IO_REPARSE_TAG_STORAGE_SYNC` (Azure File Sync), `IO_REPARSE_TAG_ONEDRIVE`,
/// `IO_REPARSE_TAG_PROJFS`.
const SYNC_TAGS: [u32; 4] = [0x8000_0015, 0x8000_001E, 0x8000_0021, 0x9000_001C];

/// The only other reparse points read as they are, since they send
/// nowhere else: `IO_REPARSE_TAG_DEDUP` and `IO_REPARSE_TAG_WOF` (a
/// compressed file). Any other tag, known or not, is refused.
const PLAIN_TAGS: [u32; 2] = [0x8000_0013, 0x8000_0017];

/// A cloud file: fetched when read (`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`),
/// or kept on the device or not by the user's choice
/// (`FILE_ATTRIBUTE_PINNED`, `FILE_ATTRIBUTE_UNPINNED`).
/// `FILE_ATTRIBUTE_RECALL_ON_OPEN` (0x40000) is not one of them: it has
/// the value of `FILE_ATTRIBUTE_EA`, which a file with extended
/// attributes (WSL's, say) has too.
const CLOUD_ATTRIBUTES: u32 = 0x0040_0000 | 0x0008_0000 | 0x0010_0000;

/// What one path is, for the install rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathCheck {
    /// Only the user, SYSTEM, Administrators and TrustedInstaller can
    /// change it.
    Kept,
    /// Someone else can, or it is a link (a symlink, a junction, a mount
    /// point, an app execution alias) that sends it elsewhere.
    Open,
    /// Kept in sync by a cloud service (OneDrive and the like). Its sync
    /// engine runs as the user and writes what a sharing partner changed,
    /// so the DACL does not keep others out.
    Synced,
}

/// [`PathCheck`] for `path` (a file or a folder): kept when one of them
/// owns it and the DACL lets nobody else write to it, delete it or change
/// its permissions. `Err` when it cannot be read.
pub(crate) fn only_trusted_can_change(path: &Path) -> std::io::Result<PathCheck> {
    let user = UserSid::current()?;
    check(path, |security| {
        Ok(security.owner_is_trusted(user) && security.others(user, WRITE_RIGHTS)?.is_empty())
    })
}

/// [`PathCheck`] for each folder above `folder`, every one checked even
/// after one cannot be read. One is kept when it is owned by one of them
/// and no entry that applies to it gives anyone else `FILE_DELETE_CHILD`
/// or a way to take the DACL, nor `DELETE` except on the drive's root,
/// which cannot be deleted: so nobody else can move `folder` away and put
/// another of that name in its place. Entries only handed down to new
/// files and folders are not counted (the folder's own check sees what it
/// inherited).
pub(crate) fn folders_above_are_kept(folder: &Path) -> Vec<std::io::Result<PathCheck>> {
    let user = match UserSid::current() {
        Ok(user) => user,
        Err(error) => return vec![Err(error)],
    };
    folder
        .ancestors()
        .skip(1)
        .map(|above| {
            let rights = if above.parent().is_none() {
                TAKEOVER_RIGHTS
            } else {
                TAKEOVER_RIGHTS | DELETE.0
            };
            check(above, |security| {
                Ok(security.owner_is_trusted(user)
                    && security.others_here(user, rights)?.is_empty())
            })
        })
        .collect()
}

/// The size of the sync root query's answer (an 8-byte id).
const SYNC_ROOT_INFO_SIZE: u32 = std::mem::size_of::<CF_SYNC_ROOT_BASIC_INFO>() as u32;

/// `path` is in a folder a cloud sync engine registered as its sync root
/// (OneDrive and the like, `CfGetSyncRootInfoByPath`), whatever its
/// files' attributes and tags show this process: from nogoji.exe a
/// OneDrive file kept on the PC showed neither the cloud tag nor the
/// reparse attribute (Windows 11, 2026-12-06), only this query found it.
/// How a failed query reads is [`sync_root_answer`]'s; a failure it cannot
/// read is an error, so a query that cannot answer does not pass. Each
/// failure but the plain "not under a sync root" is logged by its code
/// (never the path).
pub(crate) fn in_sync_root(path: &Path) -> std::io::Result<bool> {
    let mut info = CF_SYNC_ROOT_BASIC_INFO::default();
    // SAFETY: the buffer is a CF_SYNC_ROOT_BASIC_INFO, writable for the
    // size passed; the path lives for the call.
    let found = unsafe {
        CfGetSyncRootInfoByPath(
            &HSTRING::from(path.as_os_str()),
            CF_SYNC_ROOT_INFO_BASIC,
            (&raw mut info).cast(),
            SYNC_ROOT_INFO_SIZE,
            None,
        )
    };
    let Err(error) = found else {
        return Ok(true);
    };
    let code = error.code();
    if code != ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT.to_hresult() {
        log::line(&format!(
            "sign-in item: sync root query answered {:#010x}",
            code.0
        ));
    }
    sync_root_answer(code).ok_or_else(|| error.into())
}

/// What a failed sync root query says, by its code; `None` when it says
/// nothing (the folder is then not known to be safe).
/// - `ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT`: not in a sync root.
/// - `ERROR_INVALID_FUNCTION`, `ERROR_NOT_SUPPORTED`: the Cloud Files
///   filter (cldflt) is not on that volume (a FAT drive, an LTSC or
///   Server install without it), so no Cloud Files sync engine can write
///   there: not in a sync root.
/// - `ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING`: a sync root whose client is
///   not running yet (OneDrive at sign-in): in one.
fn sync_root_answer(code: HRESULT) -> Option<bool> {
    let not_in_one = [
        ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT,
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SUPPORTED,
    ];
    if not_in_one.iter().any(|error| error.to_hresult() == code) {
        Some(false)
    } else if code == ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING.to_hresult() {
        Some(true)
    } else {
        None
    }
}

fn check(
    path: &Path,
    kept: impl FnOnce(&Security) -> std::io::Result<bool>,
) -> std::io::Result<PathCheck> {
    let file = open_options(
        (READ_CONTROL | FILE_READ_ATTRIBUTES).0,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
    )
    .open(path)?;
    let info: FILE_ATTRIBUTE_TAG_INFO = info_by_handle(&file)?;
    if let Some(found) = by_attributes(info.FileAttributes, info.ReparseTag) {
        return Ok(found);
    }
    let security = Security::of(&file)?;
    Ok(if kept(&security)? {
        PathCheck::Kept
    } else {
        PathCheck::Open
    })
}

/// What the attributes and reparse tag alone decide; `None` when the
/// permissions must: a plain file or folder, or one of [`PLAIN_TAGS`].
/// Links, app execution aliases and every tag not named here are open.
pub(super) fn by_attributes(attributes: u32, tag: u32) -> Option<PathCheck> {
    if attributes & CLOUD_ATTRIBUTES != 0 {
        return Some(PathCheck::Synced);
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 || PLAIN_TAGS.contains(&tag) {
        return None;
    }
    if tag & CLOUD_TAG_MASK == CLOUD_TAG || SYNC_TAGS.contains(&tag) {
        Some(PathCheck::Synced)
    } else {
        Some(PathCheck::Open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPARSE: u32 = FILE_ATTRIBUTE_REPARSE_POINT.0;
    const SYMLINK: u32 = 0xA000_000C;
    const JUNCTION: u32 = 0xA000_0003;
    const APPEXECLINK: u32 = 0x8000_001B;
    const WOF: u32 = 0x8000_0017;
    const DEDUP: u32 = 0x8000_0013;

    #[test]
    fn cloud_files_are_synced_by_tag_or_by_attribute() {
        for tag in [
            0x9000_001A,
            0x9000_101A,
            0x9000_701A,
            0x9000_F01A,
            // Azure File Sync, the older OneDrive tags, ProjFS.
            0x8000_001E,
            0x8000_0015,
            0x8000_0021,
            0x9000_001C,
        ] {
            assert_eq!(
                by_attributes(REPARSE, tag),
                Some(PathCheck::Synced),
                "{tag:#x}"
            );
        }
        // Recall on data access, pinned, unpinned.
        for attribute in [0x0040_0000, 0x0008_0000, 0x0010_0000] {
            assert_eq!(
                by_attributes(attribute, 0),
                Some(PathCheck::Synced),
                "{attribute:#x}"
            );
        }
        // A OneDrive file not on this PC, as listed on a Windows 11 PC.
        assert_eq!(
            by_attributes(0x0040_1620, 0x9000_601A),
            Some(PathCheck::Synced)
        );
    }

    #[test]
    fn links_aliases_and_unknown_tags_are_open() {
        // An unknown tag, HSM, DFS and an app streaming one.
        for tag in [
            SYMLINK,
            JUNCTION,
            APPEXECLINK,
            0x8000_00FF,
            0xC000_0004,
            0x8000_000A,
            0xC000_0014,
        ] {
            assert_eq!(
                by_attributes(REPARSE, tag),
                Some(PathCheck::Open),
                "{tag:#x}"
            );
        }
    }

    #[test]
    fn plain_files_and_compressed_ones_are_judged_by_their_permissions() {
        assert_eq!(by_attributes(0, 0), None);
        assert_eq!(by_attributes(REPARSE, WOF), None);
        assert_eq!(by_attributes(REPARSE, DEDUP), None);
        // A tag without the reparse attribute is not read.
        assert_eq!(by_attributes(0, SYMLINK), None);
        // Extended attributes (WSL keeps its metadata in them) share their
        // bit with "recall on open": not a cloud file.
        assert_eq!(by_attributes(0x0004_0000, 0), None);
    }

    #[test]
    fn a_folder_outside_any_sync_root_is_not_in_one() {
        // Answered "no", not an error: Temp and every folder above it, up
        // to the drive's root, and a system folder.
        let temp = std::env::temp_dir().canonicalize().expect("temp folder");
        for path in temp.ancestors() {
            assert_eq!(
                in_sync_root(path).map_err(|error| error.raw_os_error()),
                Ok(false),
                "{}",
                path.display()
            );
        }
        assert_eq!(in_sync_root(Path::new(r"\\?\C:\Windows")).ok(), Some(false));
    }

    #[test]
    fn each_failed_sync_root_query_reads_by_its_code() {
        let answer =
            |error: windows::Win32::Foundation::WIN32_ERROR| sync_root_answer(error.to_hresult());
        assert_eq!(answer(ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT), Some(false));
        // No Cloud Files filter on the volume: nothing can sync there.
        assert_eq!(answer(ERROR_INVALID_FUNCTION), Some(false));
        assert_eq!(answer(ERROR_NOT_SUPPORTED), Some(false));
        // A sync root whose client has not started yet.
        assert_eq!(answer(ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING), Some(true));
        // Anything else says nothing, on purpose ERROR_NOT_A_CLOUD_SYNC_ROOT
        // too: not seen for a plain folder here (C:\Windows and Temp gave
        // NOT_UNDER_SYNC_ROOT). If a PC logs it for one, it joins the
        // "not in one" codes.
        for unknown in [
            windows::Win32::Foundation::ERROR_ACCESS_DENIED,
            windows::Win32::Foundation::ERROR_FILE_NOT_FOUND,
            windows::Win32::Foundation::ERROR_NOT_A_CLOUD_SYNC_ROOT,
        ] {
            assert_eq!(answer(unknown), None, "{unknown:?}");
        }
    }

    /// Not a check of nogoji's code but of this PC: the OneDrive folder
    /// (`%OneDrive%`) is a sync root and the folder above it is not. Run
    /// with `--ignored` on a PC signed in to OneDrive.
    #[test]
    #[ignore = "needs this PC's OneDrive folder"]
    fn onedrive_on_this_pc() {
        let root = std::env::var_os("OneDrive").expect("a OneDrive folder");
        let root = Path::new(&root).canonicalize().expect("OneDrive folder");
        assert_eq!(in_sync_root(&root).ok(), Some(true));
        let above = root.parent().expect("a folder above");
        assert_eq!(in_sync_root(above).ok(), Some(false));
    }
}
