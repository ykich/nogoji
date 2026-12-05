//! Windows. Same names and signatures as the macOS module (the names the
//! common code may use are the one list in `seam_names!` in
//! `platform/mod.rs`; nothing else leaves `platform`).
//!
//! - **Implemented**:
//!   - `fs`: owner-only files and folders, link refusal, file identity,
//!     and the `.part` rename through its open handle. Its module doc says
//!     how each rule maps to Windows (protected DACLs, name-surrogate
//!     reparse points, `FileIdInfo` + `ChangeTime`,
//!     `ErrorKind::Unsupported` off NTFS/ReFS).
//!   - the target window and refocusing (`apps`), and `can_drive`
//!     (`drive`): consoles, terminals, remote-desktop and virtual-machine
//!     windows, programs whose name cannot be read, elevated windows and
//!     focused password fields are refused before the clipboard is
//!     touched; any check that cannot be made refuses too. The VS Code
//!     integrated terminal cannot be told apart from its editor;
//!   - keys (`keys`, `SendInput`), the clipboard (`clipboard`,
//!     `clipdata`, `clipsnap`, `clipformat`), the focused element (`focus`, UI
//!     Automation, with a caret check for editors that draw their own
//!     text);
//!   - a first `place_window` (`window`): centred on the display under the
//!     mouse.
//! - **Still a compile-only stub**: `shell`, `autostart` and `hotkey`
//!   below; their functions panic with `unimplemented!`.
//!
//! # Threading
//!
//! Nothing here needs Tauri's main thread: the window, input and
//! clipboard calls are answered on the flow's own thread. The clipboard is
//! opened with a hidden message-only window of that thread as its owner;
//! UI Automation runs in that thread's COM apartment. So `CallError` only
//! comes from placing the window.
//!
//! # Open questions
//!
//! - **Hotkey**: the default must not be Ctrl+Alt (AltGr on some layouts);
//!   the one below is a placeholder.
//! - **Clipboard history**: the selection the target program copies on
//!   Ctrl+C is written by that program, so Windows' clipboard history
//!   (Win+V) keeps it; only nogoji's own text carries the opt-out formats.

// The stubs below: their arguments are not used until batch 3. Every
// implemented module turns the lints back on for itself.
#![allow(dead_code, unused_variables)]

#[warn(dead_code, unused_variables)]
mod apps;
#[warn(dead_code, unused_variables)]
pub mod clipboard;
#[warn(dead_code, unused_variables)]
mod clipdata;
#[warn(dead_code, unused_variables)]
mod clipformat;
#[warn(dead_code, unused_variables)]
mod clipsnap;
#[warn(dead_code, unused_variables)]
mod drive;
#[warn(dead_code, unused_variables)]
mod focus;
#[warn(dead_code, unused_variables)]
mod keys;
#[warn(dead_code, unused_variables)]
mod linecopy;
#[warn(dead_code, unused_variables)]
mod window;
#[warn(dead_code, unused_variables)]
mod winfocus;

pub use apps::{frontmost, input_permitted, return_focus, Target, REFOCUS_TIMEOUT};
pub use clipboard::ClipboardCallError;
pub use clipdata::ClipboardWriteError;
pub use clipsnap::ClipboardSnapshot;
pub use drive::{can_drive, TargetRefusal};
pub use focus::{focused_element, loggable_role};
pub use keys::{send, wait_keys_released, KEY_RELEASE_TIMEOUT};
pub use window::place_window;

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
