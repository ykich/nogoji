//! This thread's COM apartment for the duration of one call.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED,
};

use crate::log;

/// A mode clash was logged (it is logged once).
static CLASH_LOGGED: AtomicBool = AtomicBool::new(false);

/// Entered for one call; left on drop. A thread already in another
/// apartment keeps it (and is not uninitialised here).
pub(super) struct ComApartment {
    entered: bool,
    /// Not `Send`: it must be dropped on the thread that entered.
    _this_thread: std::marker::PhantomData<*const ()>,
}

impl ComApartment {
    /// The multithreaded apartment (UI Automation).
    pub(super) fn multithreaded() -> Self {
        Self::enter(COINIT_MULTITHREADED)
    }

    /// A single-threaded apartment, which the Shell's own calls ask for
    /// (`ShellExecuteExW`, `SHOpenFolderAndSelectItems`).
    pub(super) fn single_threaded() -> Self {
        Self::enter(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
    }

    fn enter(mode: COINIT) -> Self {
        // SAFETY: plain initialisation; S_OK and S_FALSE both need a
        // matching CoUninitialize, a mode clash (an error) does not.
        let result = unsafe { CoInitializeEx(None, mode) };
        // The call goes on in the thread's other apartment; worth a line
        // (once per run) when a Shell or UI Automation call then fails.
        if result == RPC_E_CHANGED_MODE && !CLASH_LOGGED.swap(true, Ordering::Relaxed) {
            log::line(&format!(
                "com: thread already in another apartment (wanted {:#x})",
                mode.0
            ));
        }
        Self {
            entered: result.is_ok(),
            _this_thread: std::marker::PhantomData,
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: matches the successful CoInitializeEx above, on the
            // same thread (the value is not Send).
            unsafe { CoUninitialize() };
        }
    }
}
