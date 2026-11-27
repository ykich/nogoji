//! Frontmost-app tracking, re-activation and the permission check.

use std::thread::sleep;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
};
use tauri::AppHandle;

use super::main_thread::{on_main, MainThreadError};

const UNKNOWN_BUNDLE_ID: &str = "<unknown>";
/// Pause between frontmost checks while waiting for a focus change.
const FRONTMOST_POLL: Duration = Duration::from_millis(10);
pub const REACTIVATE_TIMEOUT: Duration = Duration::from_millis(1_000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRef {
    pub pid: i32,
    pub bundle_id: String,
}

impl AppRef {
    /// True when this is nogoji's own process.
    pub fn is_self(&self) -> bool {
        u32::try_from(self.pid).is_ok_and(|pid| pid == std::process::id())
    }
}

#[derive(Debug)]
pub enum AppError {
    NotRunning,
    FocusTimeout { activate_accepted: bool },
    MainThread(MainThreadError),
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => write!(f, "original app is no longer running"),
            Self::FocusTimeout { activate_accepted } => write!(
                f,
                "original app did not become frontmost in time (activate_accepted={activate_accepted})"
            ),
            Self::MainThread(error) => write!(f, "{error}"),
        }
    }
}

/// Accessibility trust: required for synthetic key events to reach other apps.
pub fn accessibility_trusted() -> bool {
    unsafe { objc2_application_services::AXIsProcessTrusted() }
}

/// Main thread only (enforced by the marker).
fn frontmost_now(_mtm: MainThreadMarker) -> Option<AppRef> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    Some(AppRef {
        pid: app.processIdentifier(),
        bundle_id: app
            .bundleIdentifier()
            .map(|id| id.to_string())
            .unwrap_or_else(|| UNKNOWN_BUNDLE_ID.to_owned()),
    })
}

/// The frontmost app, asked on the main thread. The main run loop is free,
/// so the answer is current (the spike had to spin the run loop by hand).
pub fn frontmost(app: &AppHandle) -> Result<Option<AppRef>, MainThreadError> {
    on_main(app, frontmost_now)
}

pub struct Refocused {
    pub waited: Duration,
    /// Return value of the activate request. Informational only: the
    /// frontmost poll is what decides success.
    pub activate_accepted: bool,
}

/// Asks `target` to activate. Cooperative activation (macOS 14+): we yield,
/// then the target activates. `None` when the target is gone.
fn request_activation(mtm: MainThreadMarker, pid: i32) -> Option<bool> {
    let target = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    NSApplication::sharedApplication(mtm).yieldActivationToApplication(&target);
    Some(target.activateFromApplication_options(
        &NSRunningApplication::currentApplication(),
        NSApplicationActivationOptions::empty(),
    ))
}

/// Hands focus back to `target` and waits until it is frontmost again.
pub fn reactivate_and_wait(
    app: &AppHandle,
    target: &AppRef,
    timeout: Duration,
) -> Result<Refocused, AppError> {
    let started = Instant::now();
    let pid = target.pid;
    let activate_accepted = on_main(app, move |mtm| request_activation(mtm, pid))
        .map_err(AppError::MainThread)?
        .ok_or(AppError::NotRunning)?;
    loop {
        let current = frontmost(app).map_err(AppError::MainThread)?;
        if current.is_some_and(|current| current.pid == pid) {
            return Ok(Refocused {
                waited: started.elapsed(),
                activate_accepted,
            });
        }
        if started.elapsed() >= timeout {
            return Err(AppError::FocusTimeout { activate_accepted });
        }
        sleep(FRONTMOST_POLL);
    }
}
