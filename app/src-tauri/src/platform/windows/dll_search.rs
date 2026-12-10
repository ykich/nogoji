//! Where this process may load DLLs from, and starting without Vulkan.
//!
//! Called first in `main`, before Tauri, WebView2 or llama load anything.
//!
//! - Release builds first remove the environment variables that make the
//!   Vulkan loader or WebView2 load code from another folder, or open
//!   WebView2's remote-debugging port (all measured on 2026-12-10).
//! - The default DLL search is limited to System32
//!   (`SetDefaultDllDirectories`), and the current folder is taken out of
//!   the standard search order (`SetDllDirectoryW("")`), which a call that
//!   asks for that order still uses, for example a DLL loaded by full path
//!   for its own dependencies. So a DLL planted next to nogoji.exe, in the
//!   current folder or on PATH is never picked up by a later `LoadLibrary`.
//!   The exe's own imports are limited the same way by
//!   `/DEPENDENTLOADFLAG:0x800` (build.rs).
//! - `vulkan-1.dll` (the Vulkan loader, installed with the graphics
//!   driver) is delay-loaded (build.rs), so nogoji.exe starts on a PC
//!   without it. Before llama starts, this module loads it from System32
//!   and checks that it has every function the exe imports from it; when
//!   either fails it turns ggml's Vulkan backend off, so ggml never calls
//!   into it and the app runs on the CPU (the usual no-GPU text is shown).
//!
//! Not covered, accepted: Vulkan layers registered in HKCU (implicit
//! layers) are still loaded; a program running as the same user could
//! replace nogoji.exe in its per-user install folder anyway.
//!
//! Limits of this module:
//!
//! - `cuda` on Windows is for development only. The CUDA runtime DLLs are
//!   not in System32, so a `cuda` build gets neither the System32-only
//!   import flag nor the runtime search limit (build.rs prints a warning,
//!   this module logs one line, and the release build refuses `cuda`).
//! - llama-cpp's `dynamic-backends` / `dynamic-link` features must stay
//!   off: they load `ggml-*.dll` by full path from the exe's folder, which
//!   none of this limits.
//! - "Release" below means `not(debug_assertions)`: the release profile,
//!   which the installer is built with.
//! - MSVC targets only (the link arguments in build.rs are set for
//!   `*-windows-msvc`).

use crate::log;

/// `LOAD_LIBRARY_SEARCH_SYSTEM32`.
#[cfg(any(not(feature = "cuda"), feature = "vulkan"))]
const SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// The environment variable ggml reads (with the C runtime's `getenv`) to
/// skip its Vulkan backend.
#[cfg(feature = "vulkan")]
const GGML_DISABLE_VULKAN: &std::ffi::CStr = c"GGML_DISABLE_VULKAN";

/// The functions the exe imports from `vulkan-1.dll` (`dumpbin /imports`,
/// delay load section), as of llama-cpp-sys-2 0.1.161. An old loader
/// without one of them would make the delay-load helper end the process at
/// the first call. tools/release_build.ps1 compares this list with the
/// built exe's delay imports and fails when they differ; update it after a
/// llama-cpp-sys-2 update.
#[cfg(feature = "vulkan")]
const VULKAN_IMPORTS: [&std::ffi::CStr; 4] = [
    c"vkGetInstanceProcAddr",
    c"vkGetDeviceProcAddr",
    c"vkGetPhysicalDeviceFeatures2",
    c"vkCmdCopyBuffer",
];

/// Removed in release builds before anything reads them. The Vulkan ones
/// make the loader load drivers or layers from any folder. The WebView2
/// ones (Microsoft's list in the `CreateCoreWebView2EnvironmentWithOptions`
/// reference, checked on 2026-12-10, plus the older
/// `WEBVIEW2_RELEASE_CHANNEL_PREFERENCE`) choose another browser folder or
/// release channel, add command-line switches (such as a remote-debugging
/// port), or attach a script debugger. Kept: WEBVIEW2_USER_DATA_FOLDER (it
/// only moves WebView2's data, though it does override the data folder
/// Tauri gives; measured on 2026-12-10) and COREWEBVIEW2_MAX_INSTANCES (how many old
/// runtime versions are kept). The same settings in HKCU's WebView2 policy
/// key are not covered: only a program running as the same user can write
/// them. VK_LOADER_LAYERS_DISABLE is never set: implicit layers include
/// vendor ones, such as the one that picks the discrete GPU on laptops.
#[cfg(not(debug_assertions))]
const REMOVED_ENV: [&std::ffi::CStr; 16] = [
    c"VK_ICD_FILENAMES",
    c"VK_DRIVER_FILES",
    c"VK_ADD_DRIVER_FILES",
    c"VK_LAYER_PATH",
    c"VK_ADD_LAYER_PATH",
    c"VK_IMPLICIT_LAYER_PATH",
    c"VK_ADD_IMPLICIT_LAYER_PATH",
    c"VK_INSTANCE_LAYERS",
    c"VK_LOADER_LAYERS_ENABLE",
    c"WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
    c"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
    c"WEBVIEW2_CHANNEL_SEARCH_KIND",
    c"WEBVIEW2_RELEASE_CHANNELS",
    c"WEBVIEW2_RELEASE_CHANNEL_PREFERENCE",
    c"WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER",
    c"WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
];

// Declared by hand: the `windows` crate's `Win32_System_LibraryLoader`
// feature is not enabled, and adding it changes Cargo.toml.
#[cfg(not(feature = "cuda"))]
#[link(name = "kernel32")]
extern "system" {
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn SetDllDirectoryW(path: *const u16) -> i32;
}

#[cfg(feature = "vulkan")]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(
        name: *const u16,
        file: *mut std::ffi::c_void,
        flags: u32,
    ) -> *mut std::ffi::c_void;
    fn GetProcAddress(
        module: *mut std::ffi::c_void,
        name: *const std::ffi::c_char,
    ) -> *mut std::ffi::c_void;
}

#[cfg(any(feature = "vulkan", test, not(debug_assertions)))]
extern "C" {
    /// The C runtime's own environment, which `getenv` reads. MSVC links
    /// the C runtime by default, so no `#[link]` is needed.
    fn _putenv_s(name: *const std::ffi::c_char, value: *const std::ffi::c_char) -> i32;
}

#[cfg(feature = "vulkan")]
extern "C" {
    fn getenv(name: *const std::ffi::c_char) -> *const std::ffi::c_char;
}

/// Cleans the environment (release builds), limits the DLL search (not in
/// `cuda` builds) and, with the `vulkan` feature, turns Vulkan off when its loader cannot be
/// used. Logs one line for each step that does not go as planned; never
/// fails the start.
pub fn prepare_process() {
    #[cfg(not(debug_assertions))]
    remove_redirecting_env();
    #[cfg(not(feature = "cuda"))]
    limit_dll_search();
    #[cfg(feature = "cuda")]
    log::line("dll search: not limited in cuda builds (development only)");
    #[cfg(feature = "vulkan")]
    keep_vulkan_optional();
}

/// The error code of the last failed Windows call on this thread.
#[cfg(any(not(feature = "cuda"), feature = "vulkan"))]
fn last_error() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

#[cfg(not(debug_assertions))]
fn remove_redirecting_env() {
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    for name in REMOVED_ENV {
        let Ok(text) = name.to_str() else { continue };
        if std::env::var_os(text).is_none() {
            continue;
        }
        // An empty value removes the variable from both the C runtime's
        // copy and the Win32 block (the loaders read the Win32 one).
        match put_crt_env(name, c"") {
            Ok(()) => removed.push(text),
            Err(_) => failed.push(text),
        }
    }
    // Names only: the values may hold paths or switches.
    if !removed.is_empty() {
        log::line(&format!("env: removed {}", removed.join(", ")));
    }
    if !failed.is_empty() {
        log::line(&format!("env: could not remove {}", failed.join(", ")));
    }
}

#[cfg(not(feature = "cuda"))]
fn limit_dll_search() {
    // SAFETY: plain call with a constant flag.
    if unsafe { SetDefaultDllDirectories(SEARCH_SYSTEM32) } == 0 {
        let code = last_error();
        log::line(&format!(
            "dll search: SetDefaultDllDirectories failed (error {code}); default search kept"
        ));
    }
    let empty = [0u16];
    // SAFETY: `empty` is a NUL-terminated (empty) UTF-16 string that
    // outlives the call.
    if unsafe { SetDllDirectoryW(empty.as_ptr()) } == 0 {
        let code = last_error();
        log::line(&format!(
            "dll search: SetDllDirectoryW(\"\") failed (error {code}); current folder kept"
        ));
    }
}

#[cfg(feature = "vulkan")]
fn keep_vulkan_optional() {
    let name: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
    // SAFETY: `name` is NUL-terminated UTF-16 and outlives the call.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), SEARCH_SYSTEM32) };
    let reason = if module.is_null() {
        let code = last_error();
        format!("vulkan-1.dll not loadable from System32 (error {code})")
    } else {
        match missing_import(module) {
            // The module is kept loaded (no FreeLibrary): the delay-load
            // helper then finds this same System32 copy already in the
            // process when ggml first calls into it.
            None => return,
            Some(function) => format!("vulkan-1.dll in System32 has no {function} (too old)"),
        }
    };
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
    log::line(&format!("vulkan: {reason}; {disabled}"));
}

/// `gpu_enabled = false` in config.toml: turns ggml's Vulkan backend off
/// too, so llama does not even list the Vulkan drivers (a broken driver can
/// crash there). Call before the model thread starts. A value already set
/// (by the user, or by [`prepare_process`] when the loader is unusable) is
/// kept: ggml only checks that the variable exists. It is looked for in
/// the C runtime's copy, the one ggml reads.
///
/// `main` has already loaded `vulkan-1.dll` itself (see [`prepare_process`]);
/// that alone lists no drivers, which happens only when ggml creates a
/// Vulkan instance.
#[cfg(feature = "vulkan")]
pub fn turn_vulkan_off_by_config() {
    if crt_has(GGML_DISABLE_VULKAN) {
        log::line("vulkan: gpu off by config; GGML_DISABLE_VULKAN already set, kept");
        return;
    }
    // Threads: this runs in Tauri's setup, after Tauri's own threads have
    // started but before llama or ggml run on any thread (ggml reads the
    // variable once, at its first backend call). The UCRT serializes
    // `_putenv_s` and `getenv` with its environment lock, and adding a name
    // does not free the strings of other variables, so a `getenv` result
    // held elsewhere stays valid; only code reading `environ` directly,
    // without the lock, could race, and none is expected here. The Win32
    // copy is updated under the process's own lock, and Rust's `std::env`
    // reads that copy.
    match put_crt_env(GGML_DISABLE_VULKAN, c"1") {
        Ok(()) => log::line("vulkan: gpu off by config; Vulkan backend off"),
        Err(rc) => log::line(&format!(
            "vulkan: gpu off by config, but the Vulkan backend could not be turned off (_putenv_s {rc}); the drivers are still listed"
        )),
    }
}

/// Whether `name` is in the C runtime's environment (what `getenv`, and so
/// ggml, sees).
#[cfg(feature = "vulkan")]
fn crt_has(name: &std::ffi::CStr) -> bool {
    // SAFETY: `name` is NUL-terminated; only whether the result is null is
    // used, the string it may point to is not read.
    !unsafe { getenv(name.as_ptr()) }.is_null()
}

/// Without the `vulkan` feature there is no Vulkan backend to turn off.
#[cfg(not(feature = "vulkan"))]
pub fn turn_vulkan_off_by_config() {}

/// The first of [`VULKAN_IMPORTS`] that `module` does not export.
#[cfg(feature = "vulkan")]
fn missing_import(module: *mut std::ffi::c_void) -> Option<&'static str> {
    VULKAN_IMPORTS.into_iter().find_map(|function| {
        // SAFETY: `module` is a loaded module handle, kept loaded, and
        // `function` is a NUL-terminated string that outlives the call.
        let address = unsafe { GetProcAddress(module, function.as_ptr()) };
        address.is_null().then(|| function.to_str().unwrap_or("?"))
    })
}

/// Sets a variable in the C runtime's environment, the copy that `getenv`
/// reads (and, through it, ggml); an empty value removes it.
///
/// `std::env::set_var` is not enough: it calls `SetEnvironmentVariableW`,
/// which changes only the Win32 environment block. The C runtime keeps its
/// own copy, taken when the process started, and `getenv` reads that copy;
/// measured on 2026-12-09, ggml did not see a value set with `set_var`.
/// `_putenv_s` updates the C runtime's copy (and the Win32 block too).
///
/// It reaches ggml only while the exe holds one C runtime. Tauri's build
/// links the "hybrid" one (VCRUNTIME static, the UCRT from Windows'
/// ucrtbase.dll), so llama.cpp's static objects and this call share the
/// UCRT DLL's environment; measured on 2026-12-10 with both a default and a
/// static-CRT build (`+crt-static`, `LLAMA_STATIC_CRT=1`,
/// `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`, which the release build
/// needs and will check). `LLAMA_LIB_PROFILE=Debug` builds llama.cpp with
/// the debug C runtime, a second copy: then this no longer reaches ggml.
#[cfg(any(feature = "vulkan", test, not(debug_assertions)))]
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
    fn put_crt_env_with_empty_value_removes_from_both_copies() {
        let name = c"NOGOJI_TEST_PUT_CRT_ENV_REMOVE";
        assert_eq!(put_crt_env(name, c"1"), Ok(()));
        assert_eq!(
            std::env::var("NOGOJI_TEST_PUT_CRT_ENV_REMOVE").as_deref(),
            Ok("1")
        );
        assert_eq!(put_crt_env(name, c""), Ok(()));
        assert_eq!(crt_getenv(name), None);
        assert!(std::env::var_os("NOGOJI_TEST_PUT_CRT_ENV_REMOVE").is_none());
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
