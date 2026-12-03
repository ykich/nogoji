//! OS-specific code, one submodule per operating system. Only macOS exists
//! today (the crate builds only there), so the `cfg` below is a marker for
//! where a Windows module will sit later.
//!
//! Code outside `platform` names only `platform::os::…`, never an OS module
//! directly: each OS module offers the same functions and types under the
//! same names (no trait objects), and `os` is the one built for this target.

use std::time::Duration;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub use macos as os;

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
