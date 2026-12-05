//! Whether anyone but the user can change what the sign-in item starts:
//! the install folder, everything right in it (nogoji.exe and any DLL
//! Windows would load beside it), and the folders above. Every path is
//! checked, even after one cannot be read, and the worst finding decides:
//! an unsafe one wins over one that could not be read.

use std::path::Path;

use super::super::fs::{folders_above_are_kept, only_trusted_can_change, PathCheck};
use crate::log;

/// The most entries read right in the install folder. A folder with more
/// (one the user picked that also holds other things) is not checked
/// further: [`Kept::TooMany`], unless one already read was unsafe.
const MAX_ENTRIES: usize = 1000;

/// What the check of an install folder found, the worst first. The order
/// of the variants is what [`worst`] decides by: keep it so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kept {
    /// Someone else can change a path, or one is a link: refused, and an
    /// item already there is unsafe.
    No,
    /// A path is kept in sync by a cloud service: refused, and unsafe.
    Synced,
    /// More than [`MAX_ENTRIES`] entries: refused; waiting does not help.
    TooMany,
    /// Some path could not be read (a passing error, a folder above the
    /// user may not read): refused, but nothing was found unsafe, so an
    /// item already there is kept.
    Unknown,
    /// Only the user, SYSTEM, Administrators and TrustedInstaller can
    /// change any of it.
    Yes,
}

/// One path's finding; `Err` when it could not be read.
type Finding = std::io::Result<PathCheck>;

/// [`Kept`] for `folder` on the real file system. Why a path could not be
/// read goes to the log (an OS error; it names no path).
pub(super) fn install_kept(folder: &Path) -> Kept {
    install_kept_up_to(folder, MAX_ENTRIES)
}

/// [`install_kept`] with at most `max_entries` entries read.
fn install_kept_up_to(folder: &Path, max_entries: usize) -> Kept {
    let mut findings = vec![only_trusted_can_change(folder)];
    findings.extend(folders_above_are_kept(folder));
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            findings.push(Err(error));
            return worst(findings, false);
        }
    };
    let mut too_many = false;
    for (count, entry) in entries.enumerate() {
        if count == max_entries {
            too_many = true;
            break;
        }
        findings.push(entry.and_then(|entry| only_trusted_can_change(&entry.path())));
    }
    worst(findings, too_many)
}

/// The worst of `findings`, with `too_many` entries left unread.
fn worst(findings: Vec<Finding>, too_many: bool) -> Kept {
    let mut kept = if too_many { Kept::TooMany } else { Kept::Yes };
    let mut logged = false;
    for finding in findings {
        let this = match finding {
            Ok(PathCheck::Kept) => Kept::Yes,
            Ok(PathCheck::Open) => Kept::No,
            Ok(PathCheck::Synced) => Kept::Synced,
            Err(error) => {
                if !logged {
                    log::line(&format!(
                        "sign-in item: a folder's permissions could not be read ({error})"
                    ));
                    logged = true;
                }
                Kept::Unknown
            }
        };
        kept = kept.min(this);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreadable() -> Finding {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    }

    #[test]
    fn the_worst_finding_decides_in_any_order() {
        use PathCheck::{Kept as K, Open, Synced};
        assert_eq!(worst(vec![Ok(K), Ok(K)], false), Kept::Yes);
        assert_eq!(worst(vec![Ok(K), unreadable()], false), Kept::Unknown);
        assert_eq!(worst(vec![unreadable(), Ok(Open)], false), Kept::No);
        assert_eq!(worst(vec![Ok(Open), unreadable()], false), Kept::No);
        assert_eq!(worst(vec![unreadable(), Ok(Synced)], false), Kept::Synced);
        assert_eq!(worst(vec![Ok(Synced), Ok(Open)], false), Kept::No);
    }

    #[test]
    fn a_folder_with_more_entries_than_the_limit_is_too_many() {
        let folder = std::env::temp_dir()
            .canonicalize()
            .expect("temp folder")
            .join(format!("nogoji-kept-limit-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        for name in ["nogoji.exe", "uninstall.exe", "a.dll"] {
            std::fs::write(folder.join(name), b"").expect("file");
        }
        let at_limit = install_kept_up_to(&folder, 3);
        std::fs::write(folder.join("b.dll"), b"").expect("file");
        let over = install_kept_up_to(&folder, 3);
        // A test folder in Temp only; a failed removal is left for Windows.
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(at_limit, Kept::Yes);
        assert_eq!(over, Kept::TooMany);
    }

    #[test]
    fn too_many_entries_is_its_own_finding_unless_one_read_is_unsafe() {
        assert_eq!(worst(vec![Ok(PathCheck::Kept)], true), Kept::TooMany);
        assert_eq!(worst(vec![unreadable()], true), Kept::TooMany);
        assert_eq!(worst(vec![Ok(PathCheck::Synced)], true), Kept::Synced);
        assert_eq!(worst(vec![Ok(PathCheck::Open)], true), Kept::No);
    }
}
