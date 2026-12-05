//! Whether nogoji runs as the user signed in to this desktop, whose HKCU
//! the sign-in item belongs in. Started as administrator with another
//! account's password, its HKCU is that account's.

use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

use super::super::apps::{open_process, raw};
use super::super::fs::runs_as_this_user;
use super::LocationProblem;
use crate::log;

/// Ok when nogoji runs as the user signed in to this desktop. Checked
/// before the item is read, turned on or turned off, so another account's
/// item is never shown or changed.
pub fn account_check() -> Result<(), LocationProblem> {
    match shell_user() {
        ShellUser::Same => Ok(()),
        ShellUser::Other => Err(LocationProblem::OtherAccount),
        ShellUser::NoShell => Err(LocationProblem::UserUnknown),
    }
}

/// Who the shell (Explorer) of this desktop runs as, next to this process.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ShellUser {
    Same,
    /// Another user, or the shell's user could not be read: nogoji can
    /// always read its own user's processes, so that means another one.
    Other,
    /// No shell window, so nobody to ask.
    NoShell,
}

pub(super) fn shell_user() -> ShellUser {
    // SAFETY: plain queries; `pid` is writable.
    let pid = unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            return ShellUser::NoShell;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(shell, Some(&raw mut pid));
        pid
    };
    if pid == 0 {
        return ShellUser::NoShell;
    }
    let Some(shell) = open_process(pid) else {
        log::line(
            "sign-in item: the shell's process could not be opened; taken as another account",
        );
        return ShellUser::Other;
    };
    match runs_as_this_user(raw(&shell)) {
        Ok(true) => ShellUser::Same,
        Ok(false) => ShellUser::Other,
        Err(error) => {
            log::line(&format!(
                "sign-in item: the shell's user could not be read ({error}); taken as another account"
            ));
            ShellUser::Other
        }
    }
}
