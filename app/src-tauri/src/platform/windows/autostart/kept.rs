//! Whether anyone but the user can change what the sign-in item starts:
//! the install folder, everything right in it (nogoji.exe and any DLL
//! Windows would load beside it), and the folders above. Every path is
//! checked, even after one cannot be read, and the worst finding decides:
//! an unsafe one wins over one that could not be read.

use std::io;
use std::path::{Path, PathBuf};

use super::super::fs::{folders_above_are_kept, in_sync_root, only_trusted_can_change, PathCheck};
use super::EXE_NAME;
use crate::log;

/// The most entries checked right in the install folder. nogoji.exe and
/// what Windows reads when it starts it are checked first, whatever their
/// number (see [`in_check_order`]); the other entries fill up to this. A
/// folder with more is [`Kept::TooMany`], unless one checked was unsafe.
const MAX_ENTRIES: usize = 1000;

/// How many entries are listed, at most, for each one checked: past
/// `MAX_ENTRIES` times this, the folder is too many without listing on.
const LISTED_PER_CHECKED: usize = 4;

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
    /// An item already there is treated as for [`Kept::Unknown`].
    TooMany,
    /// Some path could not be read (a passing error, a folder above the
    /// user may not read): refused, but nothing was found unsafe. An item
    /// already there is kept in a default folder; outside one, the startup
    /// refresh removes it when it points here and the default folders are
    /// all known (`autostart::unsafe_location`).
    Unknown,
    /// Only the user, SYSTEM, Administrators and TrustedInstaller can
    /// change any of it.
    Yes,
}

/// One path's finding; `Err` when it could not be read.
type Finding = io::Result<PathCheck>;

/// [`Kept`] for `folder` on the real file system. Why a path could not be
/// read goes to the log (an OS error; it names no path).
pub(super) fn install_kept(folder: &Path) -> Kept {
    install_kept_with(folder, MAX_ENTRIES, in_sync_root)
}

/// [`install_kept`] with at most `max_entries` entries checked (see
/// [`in_check_order`]) and the sync root query given.
fn install_kept_with(
    folder: &Path,
    max_entries: usize,
    in_sync_root: impl Fn(&Path) -> io::Result<bool>,
) -> Kept {
    // The folder and every folder above: a sync root anywhere up there
    // means a sync engine writes into the folder. A query that fails is a
    // finding of its own (unknown), not a "no".
    let mut findings: Vec<Finding> = folder
        .ancestors()
        .map(&in_sync_root)
        .filter(|found| !matches!(found, Ok(false)))
        .map(|found| found.map(|_| PathCheck::Synced))
        .collect();
    findings.push(only_trusted_can_change(folder));
    findings.extend(folders_above_are_kept(folder));
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            findings.push(Err(error));
            return worst(findings, false);
        }
    };
    let paths = entries.map(|entry| entry.map(|entry| entry.path()));
    let (checked, too_many) = in_check_order(paths, max_entries);
    findings.extend(
        checked
            .into_iter()
            .map(|path| path.and_then(|path| only_trusted_can_change(&path))),
    );
    worst(findings, too_many)
}

/// The entries to check, and whether some were left out: nogoji.exe and
/// what Windows reads when the item starts it ([`is_loaded`]: DLLs, a
/// `.manifest`, a `.local`) all, first; then the others, in the order
/// listed, until `max_entries` are taken in all. An entry that could not
/// be listed counts as another one. The loaded ones have no cap of their
/// own (a folder others cannot write to holds only what its installer put
/// there), but at most [`LISTED_PER_CHECKED`] times `max_entries` entries
/// are listed, and a longer folder is too many.
fn in_check_order(
    entries: impl IntoIterator<Item = io::Result<PathBuf>>,
    max_entries: usize,
) -> (Vec<io::Result<PathBuf>>, bool) {
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    let mut others = 0usize;
    // Listing stops too, so a folder filled with names cannot hold up
    // startup: an entry left unlisted counts as one more.
    let max_listed = max_entries.saturating_mul(LISTED_PER_CHECKED);
    for (listed, entry) in entries.into_iter().enumerate() {
        if listed == max_listed {
            others += 1;
            break;
        }
        if entry.as_ref().is_ok_and(|path| is_loaded(path)) {
            first.push(entry);
        } else {
            others += 1;
            if rest.len() < max_entries {
                rest.push(entry);
            }
        }
    }
    let room = max_entries.saturating_sub(first.len());
    rest.truncate(room);
    let too_many = others > rest.len();
    first.extend(rest);
    (first, too_many)
}

/// The extensions of what Windows reads when it starts nogoji.exe: DLLs,
/// a side-by-side manifest, and a `.local` file or folder (DLL
/// redirection).
const LOADED_EXTENSIONS: [&str; 3] = ["dll", "manifest", "local"];

/// nogoji.exe or a file Windows reads when it starts it, by name (letter
/// case ignored, as Windows does).
fn is_loaded(path: &Path) -> bool {
    let named = |wanted: &str, part: Option<&std::ffi::OsStr>| {
        part.and_then(std::ffi::OsStr::to_str)
            .is_some_and(|part| part.eq_ignore_ascii_case(wanted))
    };
    named(EXE_NAME, path.file_name())
        || LOADED_EXTENSIONS
            .iter()
            .any(|extension| named(extension, path.extension()))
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
                        "sign-in item: a path's permissions or sync state could not be read ({error})"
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
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    fn no_sync_root(_: &Path) -> io::Result<bool> {
        Ok(false)
    }

    /// A new folder in Temp, removed with what is in it when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .canonicalize()
                .expect("temp folder")
                .join(format!("nogoji-kept-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).expect("folder");
            Self(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            // A test folder in Temp only; a failed removal is left for
            // Windows' own Temp cleanup.
            let _ = std::fs::remove_dir_all(&self.0);
        }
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
        let folder = TempFolder::new("limit");
        for name in ["nogoji.exe", "uninstall.exe", "a.txt"] {
            std::fs::write(folder.0.join(name), b"").expect("file");
        }
        assert_eq!(install_kept_with(&folder.0, 3, no_sync_root), Kept::Yes);
        std::fs::write(folder.0.join("b.txt"), b"").expect("file");
        assert_eq!(install_kept_with(&folder.0, 3, no_sync_root), Kept::TooMany);
    }

    #[test]
    fn too_many_entries_is_its_own_finding_unless_one_read_is_unsafe() {
        assert_eq!(worst(vec![Ok(PathCheck::Kept)], true), Kept::TooMany);
        assert_eq!(worst(vec![unreadable()], true), Kept::TooMany);
        assert_eq!(worst(vec![Ok(PathCheck::Synced)], true), Kept::Synced);
        assert_eq!(worst(vec![Ok(PathCheck::Open)], true), Kept::No);
    }

    #[test]
    fn nogoji_and_its_dlls_are_checked_first_whatever_the_limit() {
        let listed = [
            "a.txt",
            "b.txt",
            "c.txt",
            "WebView2Loader.DLL",
            "NOGOJI.EXE",
            "nogoji.exe.manifest",
            "d.txt",
            "nogoji.exe.LOCAL",
            "vulkan-1.dll",
        ]
        .map(|name| Ok(PathBuf::from(name)));
        let names = |(checked, too_many): (Vec<io::Result<PathBuf>>, bool)| {
            let names: Vec<String> = checked
                .into_iter()
                .map(|path| path.expect("listed").display().to_string())
                .collect();
            (names, too_many)
        };
        let loaded = [
            "WebView2Loader.DLL",
            "NOGOJI.EXE",
            "nogoji.exe.manifest",
            "nogoji.exe.LOCAL",
            "vulkan-1.dll",
        ];
        // Room for one more: the first other entry listed.
        let (checked, too_many) = names(in_check_order(listed.iter().map(copy), 6));
        assert_eq!(checked, [&loaded[..], &["a.txt"]].concat());
        assert!(too_many);
        // No room left: the loaded ones still, and nothing else.
        let (checked, too_many) = names(in_check_order(listed.iter().map(copy), 3));
        assert_eq!(checked, loaded);
        assert!(too_many);
        // Room for all.
        let (checked, too_many) = names(in_check_order(listed.iter().map(copy), 9));
        assert_eq!(checked.len(), 9);
        assert!(!too_many);
    }

    /// The test's listed entries are all `Ok`; copied, as `io::Error` is
    /// not `Clone`.
    fn copy(entry: &io::Result<PathBuf>) -> io::Result<PathBuf> {
        Ok(entry.as_ref().expect("listed").clone())
    }

    #[test]
    fn listing_stops_at_four_entries_per_one_checked() {
        // Only DLLs: all would be checked, but the listing stops first.
        let dlls = |count: usize| (0..count).map(|n| Ok(PathBuf::from(format!("{n}.dll"))));
        let (checked, too_many) = in_check_order(dlls(8), 2);
        assert_eq!((checked.len(), too_many), (8, false));
        let (checked, too_many) = in_check_order(dlls(9), 2);
        assert_eq!((checked.len(), too_many), (8, true));
    }

    #[test]
    fn an_entry_that_could_not_be_listed_counts_as_another_one() {
        let entries = vec![
            Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            Ok(PathBuf::from("nogoji.exe")),
        ];
        let (checked, too_many) = in_check_order(entries, 1);
        assert!(too_many);
        assert_eq!(checked.len(), 1);
        assert!(checked[0].is_ok());
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_unknown() {
        let folder = TempFolder::new("unlisted");
        // A file in place of the folder: its permissions and the folders
        // above read as kept, but it cannot be listed.
        let file = folder.0.join("nogoji.exe");
        std::fs::write(&file, b"").expect("file");
        assert_eq!(install_kept_with(&file, 3, no_sync_root), Kept::Unknown);
    }

    #[test]
    fn a_sync_root_at_or_above_the_folder_makes_it_synced() {
        let parent = TempFolder::new("sync-root");
        let folder = parent.0.join("nogoji");
        std::fs::create_dir(&folder).expect("folder");
        std::fs::write(folder.join("nogoji.exe"), b"").expect("file");
        assert_eq!(install_kept_with(&folder, 3, no_sync_root), Kept::Yes);
        for root in [&folder, &parent.0] {
            assert_eq!(
                install_kept_with(&folder, 3, |path: &Path| Ok(path == root.as_path())),
                Kept::Synced,
                "{}",
                root.display()
            );
        }
    }

    #[test]
    fn a_sync_root_query_that_fails_is_unknown_not_a_no() {
        let folder = TempFolder::new("sync-query");
        std::fs::write(folder.0.join("nogoji.exe"), b"").expect("file");
        let failing = |path: &Path| {
            if path == folder.0.as_path() {
                Err(io::Error::from(io::ErrorKind::Other))
            } else {
                Ok(false)
            }
        };
        assert_eq!(install_kept_with(&folder.0, 3, failing), Kept::Unknown);
    }
}
