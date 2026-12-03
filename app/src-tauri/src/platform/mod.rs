//! OS-specific code, one submodule per operating system. Only macOS exists
//! today (the crate builds only there), so the `cfg` below is a marker for
//! where a Windows module will sit later.

#[cfg(target_os = "macos")]
pub mod macos;
