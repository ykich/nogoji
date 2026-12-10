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
//!   editors that draw their own text; `winfocus`). `field`, the input
//!   field kept from the copy to the paste: the focused element's process
//!   and UI Automation RuntimeId.
//! - `place_window` (`window`): next to the caret when the program in
//!   front shows one, else centred on the display under the mouse.
//! - `shell`: Explorer through the Shell, in-process (refused when nogoji
//!   runs elevated); `autostart`: where an installed nogoji.exe may be and
//!   the quoted command of its Run value; `runkey`: that value and Task
//!   Manager's mark on it, in HKCU only; `hotkey`: the default
//!   (Ctrl+Shift+X) and how keys are written.
//! - `dll_search`: run first in `main`; limits the DLL search to System32
//!   and turns ggml's Vulkan backend off when the Vulkan loader is missing.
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
pub(super) mod dll_search;
mod drive;
mod field;
mod focus;
pub mod fs;
pub mod hotkey;
mod keys;
mod linecopy;
mod runkey;
pub mod shell;
mod uia_retry;
pub(super) mod webview;
mod window;
mod winfocus;

pub use apps::{frontmost, input_permitted, return_focus, Target, REFOCUS_TIMEOUT};
pub use clipboard::ClipboardCallError;
pub use clipdata::ClipboardWriteError;
pub use clipsnap::ClipboardSnapshot;
pub use drive::{can_drive, TargetRefusal};
pub use field::{focused_field, same_field, FocusedField};
pub use focus::{focused_element, loggable_role};
pub use keys::{send, wait_keys_released, KEY_RELEASE_TIMEOUT};
pub use window::place_window;

/// `path` as the Shell and the Run key take it: `\\?\C:\…` (what
/// `canonicalize` gives) as `C:\…`, any other path as it is. `None` for a
/// `\\?\C:\…` path that is not UTF-8 or has a name ending in `.` or a
/// space: without the prefix Windows drops those and means another file.
fn win32_path(path: &std::path::Path) -> Option<&std::path::Path> {
    use std::path::{Component, Prefix};
    let verbatim_disk = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))
    );
    if !verbatim_disk {
        return Some(path);
    }
    let changed_by_windows = path.components().any(|part| match part {
        Component::Normal(name) => name
            .to_str()
            .is_none_or(|name| name.ends_with('.') || name.ends_with(' ')),
        _ => false,
    });
    if changed_by_windows {
        return None;
    }
    path.to_str()?
        .strip_prefix(r"\\?\")
        .map(std::path::Path::new)
}

/// The same text ignoring letter case as the file system does
/// (`CompareStringOrdinal`, Windows' own case table): unlike
/// `to_lowercase`, the Kelvin sign (U+212A) is not a `k`.
fn same_ignoring_case(a: &str, b: &str) -> bool {
    use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
    let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
    // The call takes i32 lengths; a path or a Run value is far shorter.
    if i32::try_from(a.len()).is_err() || i32::try_from(b.len()).is_err() {
        return false;
    }
    // SAFETY: two slices alive for the call, their lengths checked above.
    unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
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

    fn plain(path: &str) -> Option<&Path> {
        super::win32_path(Path::new(path))
    }

    #[test]
    fn only_the_verbatim_prefix_before_a_drive_letter_is_dropped() {
        assert_eq!(plain(r"\\?\C:\a\b.txt"), Some(Path::new(r"C:\a\b.txt")));
        assert_eq!(plain(r"C:\a\b.txt"), Some(Path::new(r"C:\a\b.txt")));
        assert_eq!(
            plain(r"\\?\UNC\server\share\b.txt"),
            Some(Path::new(r"\\?\UNC\server\share\b.txt"))
        );
    }

    #[test]
    fn a_name_windows_would_change_without_the_prefix_is_refused() {
        assert_eq!(plain(r"\\?\C:\a.\b.txt"), None);
        assert_eq!(plain(r"\\?\C:\a \b.txt"), None);
        assert_eq!(plain(r"\\?\C:\a\b.txt."), None);
        // Inside a name they are fine.
        assert_eq!(
            plain(r"\\?\C:\a. b\c.txt"),
            Some(Path::new(r"C:\a. b\c.txt"))
        );
    }
}
