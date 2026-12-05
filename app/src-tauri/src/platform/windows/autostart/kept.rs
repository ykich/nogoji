//! Whether other users of this PC can change what the sign-in item
//! starts: the install folder, everything right in it (nogoji.exe and
//! any DLL Windows would load beside it), and the folders above.

use std::path::Path;

use super::super::fs::{folders_above_are_kept, only_trusted_can_change};
use crate::log;

/// The most entries read right in the install folder; a folder with more
/// (one the user picked that also holds other things) is not checked
/// further and counts as [`Kept::Unknown`], so startup stays quick.
const MAX_ENTRIES: usize = 1000;

/// What the check of an install folder found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
    /// Nobody but the user, SYSTEM, Administrators and TrustedInstaller can
    /// change it.
    Yes,
    /// Someone else can: refused, and an item already on is unsafe.
    No,
    /// Some permission could not be read (a passing error, a folder above
    /// the user may not read) and nothing read was unsafe: refused, but an
    /// item already on is kept.
    Unknown,
}

/// [`Kept`] for `folder` on the real file system. Every check is made
/// even after one fails to read, so a later "others can change it" is
/// not hidden by an earlier error. Why a check could not be made goes to
/// the log (an OS error; it names no path).
pub(super) fn install_kept(folder: &Path) -> Kept {
    let mut checks = vec![
        only_trusted_can_change(folder),
        folders_above_are_kept(folder),
    ];
    match std::fs::read_dir(folder) {
        Ok(entries) => {
            let mut count = 0;
            for entry in entries {
                count += 1;
                if count > MAX_ENTRIES {
                    checks.push(Err(std::io::Error::other("too many files to check")));
                    break;
                }
                checks.push(entry.and_then(|entry| only_trusted_can_change(&entry.path())));
            }
        }
        Err(error) => checks.push(Err(error)),
    }
    combine(checks)
}

/// No when any check says so, else Unknown when any could not be made.
fn combine(checks: Vec<std::io::Result<bool>>) -> Kept {
    let mut kept = Kept::Yes;
    for check in checks {
        match check {
            Ok(true) => {}
            Ok(false) => return Kept::No,
            Err(error) => {
                if kept == Kept::Yes {
                    log::line(&format!(
                        "sign-in item: a folder's permissions could not be read ({error})"
                    ));
                }
                kept = Kept::Unknown;
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreadable() -> std::io::Result<bool> {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    }

    #[test]
    fn a_check_found_unsafe_wins_over_one_that_could_not_be_made() {
        assert_eq!(combine(vec![Ok(true), Ok(true)]), Kept::Yes);
        assert_eq!(combine(vec![Ok(true), unreadable()]), Kept::Unknown);
        assert_eq!(combine(vec![unreadable(), Ok(false)]), Kept::No);
        assert_eq!(combine(vec![Ok(false), unreadable()]), Kept::No);
    }
}
