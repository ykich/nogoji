//! Windows. Same names and signatures as the macOS module (the names the
//! common code may use are the one list in `seam_names!` in
//! `platform/mod.rs`; nothing else leaves `platform`).
//!
//! - `fs`: owner-only files and folders, link refusal, file identity,
//!   and the `.part` rename through its open handle. Its module doc says
//!   how each rule maps to Windows (protected DACLs, name-surrogate
//!   reparse points, `FileIdInfo` + `ChangeTime`, `ErrorKind::Unsupported`
//!   off NTFS/ReFS).
//! - the target window and refocusing (`apps`), and `can_drive` (`drive`):
//!   consoles, terminals, remote-desktop and virtual-machine windows,
//!   programs whose name cannot be read, elevated windows and focused
//!   password fields are refused before the clipboard is touched; any
//!   check that cannot be made refuses too. The VS Code integrated
//!   terminal cannot be told apart from its editor.
//! - keys (`keys`, `SendInput`), the clipboard (`clipboard`, `clipdata`,
//!   `clipsnap`, `clipformat`, and `linecopy` for an editor's line copy),
//!   the focused element (`focus`, UI Automation, with a caret check for
//!   editors that draw their own text; `winfocus`).
//! - `place_window` (`window`): next to the caret when the program in
//!   front shows one, else centred on the display under the mouse.
//! - `shell`: Explorer through the Shell, in-process; `autostart`: where
//!   an installed nogoji.exe may be and the quoted command of its Run
//!   value; `hotkey`: the default (Ctrl+Shift+X) and how keys are written.
//!
//! # Threading
//!
//! Nothing here needs Tauri's main thread: the window, input, clipboard
//! and Shell calls are answered on the calling thread. The clipboard is
//! opened with a hidden message-only window of that thread as its owner;
//! UI Automation and the Shell run in that thread's COM apartment (`com`).
//! So `CallError` only comes from placing the window.
//!
//! # Open questions
//!
//! - **Hotkey**: a hotkey can be registered and still never arrive: a
//!   program with a low-level keyboard hook sees the keys first. nogoji
//!   cannot tell; the user only sees that nothing happens (or what that
//!   program does with the keys) and picks another hotkey in Settings.
//! - **Clipboard history**: the selection the target program copies on
//!   Ctrl+C is written by that program, so Windows' clipboard history
//!   (Win+V) keeps it; only nogoji's own text carries the opt-out formats.

mod apps;
pub mod autostart;
pub mod clipboard;
mod clipdata;
mod clipformat;
mod clipsnap;
mod com;
mod drive;
mod focus;
pub mod fs;
pub mod hotkey;
mod keys;
mod linecopy;
pub mod shell;
mod window;
mod winfocus;

pub use apps::{frontmost, input_permitted, return_focus, Target, REFOCUS_TIMEOUT};
pub use clipboard::ClipboardCallError;
pub use clipdata::ClipboardWriteError;
pub use clipsnap::ClipboardSnapshot;
pub use drive::{can_drive, TargetRefusal};
pub use focus::{focused_element, loggable_role};
pub use keys::{send, wait_keys_released, KEY_RELEASE_TIMEOUT};
pub use window::place_window;

/// `\\?\C:\…` (what `canonicalize` gives) as `C:\…`, the form the Shell
/// and the Run key take; any other path as it is.
fn without_verbatim_disk(path: &std::path::Path) -> &std::path::Path {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)) => path
            .to_str()
            .and_then(|text| text.strip_prefix(r"\\?\"))
            .map_or(path, std::path::Path::new),
        _ => path,
    }
}

/// A Tauri or Win32 call that placing the window needed did not complete.
#[derive(Debug)]
pub enum CallError {
    Window(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Window(error) => write!(f, "window call failed: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn only_the_verbatim_prefix_before_a_drive_letter_is_dropped() {
        let plain = |path: &str| super::without_verbatim_disk(Path::new(path)).to_owned();
        assert_eq!(plain(r"\\?\C:\a\b.txt"), Path::new(r"C:\a\b.txt"));
        assert_eq!(plain(r"C:\a\b.txt"), Path::new(r"C:\a\b.txt"));
        assert_eq!(
            plain(r"\\?\UNC\server\share\b.txt"),
            Path::new(r"\\?\UNC\server\share\b.txt")
        );
    }
}
