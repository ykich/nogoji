//! What the sign-in item's install rule asks of one path: can anyone but
//! the user, SYSTEM, Administrators and TrustedInstaller change it, or
//! does something else write to it (a sync service), or send it elsewhere
//! (a link)? Each path is opened without following a reparse point, and
//! owner, DACL, attributes and reparse tag come from that one handle.

use std::path::Path;

use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
};

use super::identity::info_by_handle;
use super::security::{Security, UserSid};
use super::{open_options, TAKEOVER_RIGHTS, WRITE_RIGHTS};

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

/// A cloud file: fetched when opened or read
/// (`FILE_ATTRIBUTE_RECALL_ON_OPEN`, `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`),
/// or kept on the device or not by the user's choice
/// (`FILE_ATTRIBUTE_PINNED`, `FILE_ATTRIBUTE_UNPINNED`).
const CLOUD_ATTRIBUTES: u32 = 0x0004_0000 | 0x0040_0000 | 0x0008_0000 | 0x0010_0000;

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
        // Recall on data access or on open, pinned, unpinned.
        for attribute in [0x0040_0000, 0x0004_0000, 0x0008_0000, 0x0010_0000] {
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
    }
}
