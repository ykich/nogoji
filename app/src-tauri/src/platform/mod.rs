//! OS-specific code, one submodule per operating system. Only macOS exists
//! today (the crate builds only there), so the `cfg` below is a marker for
//! where a Windows module will sit later.
//!
//! Code outside `platform` names only `platform::os::…`, never an OS module
//! directly: each OS module offers the same functions and types under the
//! same names (no trait objects), and `os` is the one built for this target.

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub use macos as os;
