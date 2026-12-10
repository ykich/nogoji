//! OS-specific code, one submodule per operating system. The app runs only
//! on macOS today; the Windows module is a compile-only stub (see
//! `platform/windows/mod.rs`) that panics if called.
//!
//! Code outside `platform` names only `platform::os::…`, never an OS module
//! directly: each OS module offers the same functions and types under the
//! same names (no trait objects), and `os` is the one built for this target.
//! The OS modules themselves are private, so `platform::macos::…` cannot be
//! written outside `platform`.

use std::path::PathBuf;
use std::time::Duration;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Windows only, first in `main`: limits the DLL search to System32 and
/// turns ggml's Vulkan backend off when the Vulkan loader is missing (see
/// `platform/windows/dll_search.rs`).
///
/// An exception to the seam above: macOS has nothing to do here, and the
/// call must come before anything else in the process, so `main` calls it
/// directly under `cfg(windows)` instead of through `os`.
#[cfg(windows)]
pub fn prepare_windows_process() {
    windows::dll_search::prepare_process();
}

/// Windows only, outside the seam like [`prepare_windows_process`]:
/// `gpu_enabled = false` also turns ggml's Vulkan backend off. Called in
/// `setup`, right after config.toml is read and before the model thread
/// starts.
#[cfg(windows)]
pub fn turn_vulkan_off_by_config() {
    windows::dll_search::turn_vulkan_off_by_config();
}

/// Windows only, outside the seam like [`prepare_windows_process`]: the
/// browser arguments every WebView2 window starts with (see
/// `platform/windows/webview.rs`). macOS's WKWebView takes no such
/// arguments, so the common code passes them under `cfg(windows)` in one
/// helper (`ui_windows::with_browser_args`).
#[cfg(windows)]
pub const WEBVIEW_BROWSER_ARGS: &str = windows::webview::BROWSER_ARGS;

/// Re-exports the one list of names every OS module must offer, from
/// `$os`. The list is the seam: an OS module that lacks a name does not
/// build, and anything else it makes `pub` stays inside `platform`. The
/// submodules (`autostart`, `clipboard`, `fs`, `hotkey`, `shell`) have their
/// own names checked where the common code uses them.
macro_rules! seam_names {
    ($os:ident) => {
        pub use super::$os::{
            autostart, can_drive, clipboard, focused_element, focused_field, frontmost, fs, hotkey,
            input_permitted, loggable_role, place_window, return_focus, same_field, send, shell,
            wait_keys_released, CallError, ClipboardCallError, ClipboardSnapshot,
            ClipboardWriteError, FocusedField, Target, TargetRefusal, KEY_RELEASE_TIMEOUT,
            REFOCUS_TIMEOUT,
        };
    };
}

/// The OS module built for this target, under one name.
pub mod os {
    #[cfg(target_os = "macos")]
    seam_names!(macos);
    #[cfg(windows)]
    seam_names!(windows);
}

/// Whether a look at a path follows a symlink there (see
/// `os::fs::path_identity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    /// Look at the file the link points at.
    Follow,
    /// Look at the link itself.
    NoFollow,
}

/// How `os::shell::reveal` shows a path in the file manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealAs {
    /// The file, selected in its folder.
    Selected,
    /// The folder itself (the file does not exist yet).
    Folder,
}

/// Why handing something to the OS's own app did not work.
#[derive(Debug)]
pub enum ShellError {
    /// The helper ran and reported failure.
    // Windows calls the Shell in-process and runs no helper.
    #[cfg_attr(windows, allow(dead_code))]
    Exit(std::process::ExitStatus),
    /// The helper could not be run or waited for.
    Failed(std::io::Error),
}

/// Which owner-only file `os::fs::create_private_file` opens: one kind per
/// place that creates one. The OS module creates the file for its owner
/// only from the first moment (macOS: mode 0600), never by narrowing it
/// afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateFile {
    /// The temp file written and then renamed over its target (fsutil):
    /// write only; must not exist yet, so a planted symlink is not followed.
    Temp,
    /// A download's `.part` file: read and write; must not exist yet.
    DownloadPart,
    /// A log that lines are appended to (feedback.jsonl): read and append,
    /// created if missing. A symlink at the path is refused (macOS:
    /// O_NOFOLLOW, closing the gap after the caller's symlink check) and a
    /// FIFO never blocks the open (macOS: O_NONBLOCK; the caller refuses it).
    AppendLog,
    /// A new file filled once (words.txt with its header): write only; must
    /// not exist yet, and a symlink is refused (macOS: O_NOFOLLOW).
    NewNoFollow,
}

/// What `os::fs::folder_chain` found on the way to a models folder (the
/// folder itself, or the nearest one that exists, and every folder above
/// it, and any link met on the way), or `os::fs::file_chain` on the way to
/// a model file and at the file (Q133). Someone who can rename or replace
/// one of them can put another folder or file, with a fake model of the
/// same size, where nogoji looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainCheck {
    /// Only the user (and the system: macOS root) can rename or replace
    /// any of them.
    Kept,
    /// Someone else could rename or replace this one (or write to it).
    Open(PathBuf),
    /// This one is on a volume that ignores ownership (macOS: mounted with
    /// `MNT_IGNORE_OWNERSHIP`), so its owner says nothing.
    // Windows: a removable, optical or network drive, or a share (an
    // NTFS stick made elsewhere can carry any owner).
    NoOwners(PathBuf),
    /// This one is in a folder a cloud sync engine writes to (Windows:
    /// OneDrive and the like); what a sharing partner changes lands there.
    // macOS has no sync roots to ask about.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Synced(PathBuf),
}

/// What a read-only open must guarantee beyond the access mode (see
/// `os::fs::apply_open_flags`). Each OS maps these to its own flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenFlags {
    /// A symlink at the path is refused, not followed (macOS: O_NOFOLLOW).
    pub no_follow: bool,
    /// A FIFO or device at the path does not block the open (macOS:
    /// O_NONBLOCK).
    pub no_block: bool,
    /// A terminal at the path never becomes the controlling one (macOS:
    /// O_NOCTTY).
    pub no_ctty: bool,
}

/// Focus is back on the target (see `os::return_focus`).
pub struct Refocused {
    pub waited: Duration,
    /// Return value of the activate request. Informational only: the
    /// frontmost poll is what decides success.
    pub activate_accepted: bool,
}

/// A key combination nogoji sends to the app the text comes from. Each OS
/// maps it to its own keys (macOS: Cmd+C, Cmd+V, Cmd+A, →).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Copy the selection.
    Copy,
    /// Paste the clipboard.
    Paste,
    /// Select the whole text field.
    SelectAll,
    /// Move the caret to the end of the selection, which undoes it.
    Collapse,
}

/// Whether the input field in focus right before Cmd+V is the one that was
/// in focus at the copy (see `os::same_field`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldMatch {
    Same,
    Different,
    /// The focused element could not be read (none, no permission, a
    /// timeout, or an app without an accessibility tree).
    Unreadable,
}

/// One look at the input field in focus before Cmd+V (see `os::same_field`).
pub struct FieldLook {
    pub matched: FieldMatch,
    /// The platform role of the element in focus now (macOS: its AXRole),
    /// for the log only through `os::loggable_role`; `None` when unread.
    pub role: Option<String>,
}

/// The clipboard's change counter: it moves on every write by anyone.
/// macOS: `NSPasteboard.changeCount`.
pub type ChangeCount = isize;

/// Plain text read together with the change count it was read at.
pub struct TextRead {
    /// `None` when the clipboard holds no plain text.
    pub text: Option<String>,
    pub change_count: ChangeCount,
    /// The app copied the whole current line because nothing was selected
    /// (VS Code's `editor.emptySelectionClipboard`, Visual Studio, Sakura
    /// Editor), as told by the marker it puts on the clipboard. Such a copy
    /// is not a selection: the flow treats it as "nothing was selected".
    pub from_empty_selection: bool,
    /// The copy is refused because of who wrote the clipboard (Windows:
    /// another process than the target's). The clipboard is left as it
    /// is. Always `None` on macOS.
    pub refused: Option<os::TargetRefusal>,
}

/// A transient write that failed; the clipboard may already be cleared.
pub struct WriteFailed {
    pub error: os::ClipboardWriteError,
    /// Change count right after the failed attempt.
    pub change_count: ChangeCount,
}

/// Outcome of a restore.
#[derive(Debug)]
pub struct Restored {
    pub change_count: ChangeCount,
    /// How many clear + write attempts were needed (1 = first try).
    pub attempts: u32,
    /// Types the snapshot could not capture (no data); they are absent now.
    pub types_without_data: usize,
    /// Types that had data but could not be put on a new item.
    pub failed_types: Vec<String>,
}

pub enum RestoreReport {
    Restored(Restored),
    /// Someone else wrote after us; their content is left alone.
    Skipped {
        current: ChangeCount,
        expected: ChangeCount,
    },
    Failed(os::ClipboardWriteError),
}

/// Why the proofread window could not be placed (see `os::place_window`).
pub enum PlaceError {
    /// Tauri has no native window for it.
    NoNativeWindow(tauri::Error),
    /// The OS call itself failed (macOS: the main thread did not answer).
    Call(os::CallError),
}

/// Values that pass between the common flow and the OS module must be plain
/// Rust data, owned and free of OS handles that are tied to one thread (an
/// Objective-C object, a COM pointer, a raw window handle). The flow runs on
/// its own thread and an OS module may hop to another one (macOS: the main
/// thread), so each OS module is checked here when it is built.
const _: () = {
    const fn plain_data<T: Send + Sync>() {}
    plain_data::<os::Target>();
    plain_data::<os::TargetRefusal>();
    plain_data::<os::ClipboardSnapshot>();
    plain_data::<os::ClipboardWriteError>();
    plain_data::<os::ClipboardCallError>();
    plain_data::<os::CallError>();
    // Kept in the session's shared state from the copy to the paste.
    plain_data::<os::FocusedField>();
    plain_data::<FieldMatch>();
    plain_data::<FieldLook>();
    plain_data::<crate::select_all::FocusInfo>();
    plain_data::<Refocused>();
    plain_data::<TextRead>();
    plain_data::<WriteFailed>();
    plain_data::<Restored>();
    plain_data::<RestoreReport>();
    // Answered on the download thread and the model worker's thread.
    plain_data::<ChainCheck>();
};
