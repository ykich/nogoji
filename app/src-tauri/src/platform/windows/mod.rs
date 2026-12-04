//! Windows. Same names and signatures as the macOS module (the names the
//! common code may use are the one list in `seam_names!` in
//! `platform/mod.rs`; nothing else leaves `platform`).
//!
//! - **`fs` is implemented**: owner-only files and folders, link refusal,
//!   file identity. Its module doc says how each rule maps to Windows
//!   (protected DACLs, name-surrogate reparse points, `FileIdInfo` +
//!   `ChangeTime`, `ErrorKind::Unsupported` off NTFS/ReFS).
//! - **Everything else is still a compile-only stub**: every function
//!   panics with `unimplemented!`, and the constants are placeholders. A
//!   window handle is kept as `isize`, not as the `windows` crate's `HWND`,
//!   so `Target` stays `Send + Sync`.
//!
//! # Still open in `fs`
//!
//! - **The download `.part` file** is renamed by path while open, so it is
//!   shared with `FILE_SHARE_DELETE`. The plan: a seam function that renames
//!   it through its handle (`SetFileInformationByHandle` with
//!   `FileRenameInfoEx`), after which the share flag goes.
//! - **A failed rename** of fsutil's `.tmp` file must remove it; that is
//!   common code.
//!
//! # Open questions for the rest
//!
//! - **Clipboard**: `ClipboardCallError::is_busy` is true when
//!   `OpenClipboard` kept failing (another app holds it); the common flow
//!   then stops with "clipboard busy" instead of "main thread unavailable".
//! - **Hotkey**: the default must not be Ctrl+Alt (AltGr on some layouts);
//!   the one below is a placeholder.
//! - The design notes for the rest (`Target`, `can_drive`, `return_focus`,
//!   keys, the focused element, placing the window) are in the private
//!   repository's .grill/2026-12-03-windows-port-design.md.

// The stub: fields and arguments are not used until the real code is
// written. `fs` turns the lints back on for itself.
#![allow(dead_code, unused_variables)]

use std::time::Duration;

use tauri::{AppHandle, WebviewWindow};

use crate::platform::{PlaceError, Refocused, Shortcut};
use crate::select_all::FocusInfo;
use crate::window_size::WindowSize;

/// Longest `return_focus` waits for the target to be in front again.
pub const REFOCUS_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Longest `wait_keys_released` waits.
pub const KEY_RELEASE_TIMEOUT: Duration = Duration::from_millis(2_000);

/// The window the text comes from and goes back to.
#[derive(Debug, Clone)]
pub struct Target {
    /// Top-level window (`GA_ROOT`), as an integer so the value stays
    /// `Send + Sync`.
    hwnd: isize,
    pid: u32,
}

impl Target {
    pub fn same_as(&self, other: &Target) -> bool {
        unimplemented!("windows: Target::same_as")
    }

    pub fn is_self(&self) -> bool {
        unimplemented!("windows: Target::is_self")
    }

    pub fn log_name(&self) -> &str {
        unimplemented!("windows: Target::log_name")
    }

    pub fn log_label(&self) -> String {
        unimplemented!("windows: Target::log_label")
    }
}

/// Why a target cannot be driven (none yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {}

impl TargetRefusal {
    pub fn message(self) -> &'static str {
        match self {}
    }
}

/// Declares an error type with no values yet (Display and Debug only).
macro_rules! no_error_yet {
    ($($name:ident),*) => {$(
        #[derive(Debug)]
        pub enum $name {}

        impl std::fmt::Display for $name {
            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match *self {}
            }
        }
    )*};
}

no_error_yet!(
    CallError,
    RefocusError,
    KeyError,
    ClipboardWriteError,
    ClipboardCallError
);

impl ClipboardCallError {
    /// True when another app holds the clipboard.
    pub fn is_busy(&self) -> bool {
        match *self {}
    }
}

/// The clipboard's formats, owned.
pub struct ClipboardSnapshot {
    change_count: crate::platform::ChangeCount,
}

impl ClipboardSnapshot {
    pub fn change_count(&self) -> crate::platform::ChangeCount {
        self.change_count
    }

    pub fn describe(&self) -> String {
        unimplemented!("windows: ClipboardSnapshot::describe")
    }
}

pub fn input_permitted() -> bool {
    unimplemented!("windows: input_permitted")
}

pub fn can_drive(target: &Target) -> Result<(), TargetRefusal> {
    unimplemented!("windows: can_drive")
}

pub fn frontmost(app: &AppHandle) -> Result<Option<Target>, CallError> {
    unimplemented!("windows: frontmost")
}

pub fn return_focus(app: &AppHandle, target: &Target) -> Result<Refocused, RefocusError> {
    unimplemented!("windows: return_focus")
}

pub fn send(shortcut: Shortcut) -> Result<(), KeyError> {
    unimplemented!("windows: send")
}

pub fn wait_keys_released(timeout: Duration) -> Result<Duration, KeyError> {
    unimplemented!("windows: wait_keys_released")
}

pub fn focused_element(target: &Target) -> FocusInfo {
    unimplemented!("windows: focused_element")
}

pub fn loggable_role(role: Option<&str>) -> String {
    unimplemented!("windows: loggable_role")
}

pub fn place_window(
    app: &AppHandle,
    window: &WebviewWindow,
    stored: Option<WindowSize>,
) -> Result<Option<usize>, PlaceError> {
    unimplemented!("windows: place_window")
}

pub mod clipboard {
    use tauri::AppHandle;

    use super::{ClipboardCallError, ClipboardSnapshot};
    use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

    pub fn change_count(app: &AppHandle) -> Result<ChangeCount, ClipboardCallError> {
        unimplemented!("windows: clipboard::change_count")
    }

    pub fn snapshot(app: &AppHandle) -> Result<ClipboardSnapshot, ClipboardCallError> {
        unimplemented!("windows: clipboard::snapshot")
    }

    pub fn read_text(app: &AppHandle) -> Result<TextRead, ClipboardCallError> {
        unimplemented!("windows: clipboard::read_text")
    }

    pub fn write_transient(
        app: &AppHandle,
        text: String,
    ) -> Result<Result<ChangeCount, WriteFailed>, ClipboardCallError> {
        unimplemented!("windows: clipboard::write_transient")
    }

    pub fn restore_if_unchanged(
        app: &AppHandle,
        snapshot: ClipboardSnapshot,
        expected: ChangeCount,
    ) -> Result<RestoreReport, ClipboardCallError> {
        unimplemented!("windows: clipboard::restore_if_unchanged")
    }
}

#[warn(dead_code, unused_variables)]
pub mod fs;

pub mod shell {
    use std::path::Path;

    use crate::platform::{RevealAs, ShellError};

    pub fn reveal(path: &Path, how: RevealAs) -> Result<(), ShellError> {
        unimplemented!("windows: shell::reveal")
    }

    pub fn open_permission_settings() -> Result<(), ShellError> {
        unimplemented!("windows: shell::open_permission_settings")
    }
}

pub mod autostart {
    use std::path::Path;

    /// Why the login item is not registered for this executable (none yet).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LocationProblem {}

    impl LocationProblem {
        pub fn message(self) -> &'static str {
            match self {}
        }
    }

    pub fn location_check(exe: &Path, home: &Path) -> Result<(), LocationProblem> {
        unimplemented!("windows: autostart::location_check")
    }
}

pub mod hotkey {
    use tauri_plugin_global_shortcut::{Code, Modifiers};

    /// Placeholder (see the open questions above).
    pub const DEFAULT: &str = "Ctrl+Shift+X";

    /// Placeholder: written out, so a label reads `Ctrl+Alt+X`.
    pub const MODIFIER_SYMBOLS: [(Modifiers, &str); 4] = [
        (Modifiers::CONTROL, "Ctrl+"),
        (Modifiers::ALT, "Alt+"),
        (Modifiers::SHIFT, "Shift+"),
        (Modifiers::SUPER, "Win+"),
    ];

    pub const KEY_SYMBOLS: &[(Code, &str)] = &[];

    /// What nogoji itself sends to copy and paste (Ctrl+C, Ctrl+V).
    pub const RESERVED: &[(Modifiers, Code)] = &[
        (Modifiers::CONTROL, Code::KeyC),
        (Modifiers::CONTROL, Code::KeyV),
    ];
}
