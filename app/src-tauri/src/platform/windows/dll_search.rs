//! Where this process may load DLLs from, and starting without Vulkan.
//!
//! Called first in `main`, before Tauri, WebView2 or llama load anything.
//!
//! - The default DLL search is limited to System32
//!   (`SetDefaultDllDirectories`), so a DLL planted next to nogoji.exe,
//!   in the current folder or on PATH is never picked up by a later
//!   `LoadLibrary`. The exe's own imports are limited the same way by
//!   `/DEPENDENTLOADFLAG:0x800` (build.rs).
//! - `vulkan-1.dll` (the Vulkan loader, installed with the graphics
//!   driver) is delay-loaded (build.rs), so nogoji.exe starts on a PC
//!   without it. Before llama starts, this module loads it from System32;
//!   when that fails it turns ggml's Vulkan backend off, so ggml never
//!   calls into the missing DLL and the app runs on the CPU (the usual
//!   no-GPU text is shown).
//!
//! MSVC targets only (the link arguments in build.rs are set for
//! `*-windows-msvc`).

use crate::log;

/// `LOAD_LIBRARY_SEARCH_SYSTEM32`.
const SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// The environment variable ggml reads (with the C runtime's `getenv`) to
/// skip its Vulkan backend.
#[cfg(feature = "vulkan")]
const GGML_DISABLE_VULKAN: &std::ffi::CStr = c"GGML_DISABLE_VULKAN";

// Declared by hand: the `windows` crate's `Win32_System_LibraryLoader`
// feature is not enabled, and adding it changes Cargo.toml.
#[link(name = "kernel32")]
extern "system" {
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn GetLastError() -> u32;
}

#[cfg(feature = "vulkan")]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(
        name: *const u16,
        file: *mut std::ffi::c_void,
        flags: u32,
    ) -> *mut std::ffi::c_void;
}

#[cfg(any(feature = "vulkan", test))]
extern "C" {
    /// The C runtime's own environment, which `getenv` reads. MSVC links
    /// the C runtime by default, so no `#[link]` is needed.
    fn _putenv_s(name: *const std::ffi::c_char, value: *const std::ffi::c_char) -> i32;
}

/// Limits the DLL search and, with the `vulkan` feature, turns Vulkan off
/// when its loader cannot be loaded from System32. Logs one line for each
/// step that does not go as planned; never fails the start.
pub fn prepare_process() {
    limit_dll_search();
    #[cfg(feature = "vulkan")]
    keep_vulkan_optional();
}

fn limit_dll_search() {
    // SAFETY: plain call with a constant flag.
    if unsafe { SetDefaultDllDirectories(SEARCH_SYSTEM32) } == 0 {
        // SAFETY: reads this thread's last error, set by the failed call.
        let code = unsafe { GetLastError() };
        log::line(&format!(
            "dll search: SetDefaultDllDirectories failed (error {code}); default search kept"
        ));
    }
}

#[cfg(feature = "vulkan")]
fn keep_vulkan_optional() {
    let name: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
    // SAFETY: `name` is NUL-terminated UTF-16 and outlives the call.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), SEARCH_SYSTEM32) };
    if !module.is_null() {
        // The module is kept loaded (no FreeLibrary): the delay-load helper
        // then finds this same System32 copy already in the process when
        // ggml first calls into it, instead of searching again.
        return;
    }
    // SAFETY: reads this thread's last error, set by the failed call.
    let code = unsafe { GetLastError() };
    // ggml reads the variable once, when its backends are first listed
    // (inside the first llama call), so setting it here, before llama is
    // touched, is in time. Re-check this after a llama.cpp update.
    let disabled = match put_crt_env(GGML_DISABLE_VULKAN, c"1") {
        Ok(()) => "Vulkan off, running on the CPU".to_owned(),
        // Then ggml still tries Vulkan, and the delay-load helper raises an
        // exception that ends the process when the model loads.
        Err(rc) => format!(
            "could not turn Vulkan off (_putenv_s {rc}); the app will crash when the models load"
        ),
    };
    log::line(&format!(
        "vulkan: vulkan-1.dll not loadable from System32 (error {code}); {disabled}"
    ));
}

/// Sets a variable in the C runtime's environment, the copy that `getenv`
/// reads (and, through it, ggml).
///
/// `std::env::set_var` is not enough: it calls `SetEnvironmentVariableW`,
/// which changes only the Win32 environment block. The C runtime keeps its
/// own copy, taken when the process started, and `getenv` reads that copy;
/// measured on 2026-12-09, ggml did not see a value set with `set_var`.
/// `_putenv_s` updates the C runtime's copy (and the Win32 block too). It
/// reaches ggml because both use the same C runtime: the DLL one in a
/// debug build, the static one in a release build (release_build.ps1
/// checks that the exe imports no C runtime DLL).
#[cfg(any(feature = "vulkan", test))]
fn put_crt_env(name: &std::ffi::CStr, value: &std::ffi::CStr) -> Result<(), i32> {
    // SAFETY: both pointers are NUL-terminated strings that outlive the call.
    match unsafe { _putenv_s(name.as_ptr(), value.as_ptr()) } {
        0 => Ok(()),
        rc => Err(rc),
    }
}

#[cfg(test)]
mod tests {
    use super::put_crt_env;
    use std::ffi::{c_char, CStr};

    extern "C" {
        fn getenv(name: *const c_char) -> *const c_char;
    }

    fn crt_getenv(name: &CStr) -> Option<String> {
        // SAFETY: `name` is NUL-terminated; the result, when not null,
        // points into the C runtime's environment and is copied at once.
        let value = unsafe { getenv(name.as_ptr()) };
        if value.is_null() {
            None
        } else {
            // SAFETY: non-null `getenv` results are NUL-terminated strings.
            Some(
                unsafe { CStr::from_ptr(value) }
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    #[test]
    fn put_crt_env_is_seen_by_getenv() {
        let name = c"NOGOJI_TEST_PUT_CRT_ENV";
        assert_eq!(put_crt_env(name, c"1"), Ok(()));
        assert_eq!(crt_getenv(name).as_deref(), Some("1"));
    }

    #[test]
    fn set_var_is_not_seen_by_getenv() {
        // Why put_crt_env exists: the C runtime's copy is not updated. If
        // this fails after a C runtime update, `set_var` may now reach
        // `getenv`; put_crt_env stays correct either way.
        let name = c"NOGOJI_TEST_SET_VAR_ONLY";
        // The variable is used by this test only.
        std::env::set_var("NOGOJI_TEST_SET_VAR_ONLY", "1");
        assert_eq!(crt_getenv(name), None);
    }
}
