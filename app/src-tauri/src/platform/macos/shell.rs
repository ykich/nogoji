//! Handing things to the OS's own apps: showing a file in Finder and
//! opening System Settings. Each call waits for `open` to return, so call it
//! off the main thread.

use std::path::Path;
use std::process::Command;

use crate::platform::{RevealAs, ShellError};

const OPEN_COMMAND: &str = "/usr/bin/open";
/// `open -R`: reveal (select) the file in Finder instead of opening it.
const OPEN_REVEAL_FLAG: &str = "-R";
const ACCESSIBILITY_PANE_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// Shows `path` in Finder: selected in its folder, or the folder itself.
pub fn reveal(path: &Path, how: RevealAs) -> Result<(), ShellError> {
    let mut command = Command::new(OPEN_COMMAND);
    if how == RevealAs::Selected {
        command.arg(OPEN_REVEAL_FLAG);
    }
    // Fixed command; the path is nogoji's own data folder, passed as one
    // argument (no shell).
    run(command.arg(path))
}

/// Opens System Settings at Privacy & Security > Accessibility, where
/// nogoji is allowed to send keys.
pub fn open_permission_settings() -> Result<(), ShellError> {
    // Fixed command and fixed URL; nothing here comes from user input.
    run(Command::new(OPEN_COMMAND).arg(ACCESSIBILITY_PANE_URL))
}

fn run(command: &mut Command) -> Result<(), ShellError> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(ShellError::Exit(status)),
        Err(error) => Err(ShellError::Failed(error)),
    }
}
