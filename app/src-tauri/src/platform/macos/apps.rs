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

/// The app the text comes from and goes back to. On macOS an app is a
/// process: two targets are the same when their pids are.
#[derive(Debug, Clone)]
pub struct Target {
    pub(super) pid: i32,
    bundle_id: String,
}

impl Target {
    /// True when `other` is the same app (same pid; the bundle id is only
    /// for the log).
    pub fn same_as(&self, other: &Target) -> bool {
        self.pid == other.pid
    }

    /// True when this is nogoji's own process.
    pub fn is_self(&self) -> bool {
        u32::try_from(self.pid).is_ok_and(|pid| pid == std::process::id())
    }

    /// Short name for the log: the bundle id (`<unknown>` without one).
    pub fn log_name(&self) -> &str {
        &self.bundle_id
    }

    /// Full name for the log: `<bundle id> pid=<pid>`.
    pub fn log_label(&self) -> String {
        format!("{} pid={}", self.bundle_id, self.pid)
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
fn frontmost_now(_mtm: MainThreadMarker) -> Option<Target> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    Some(Target {
        pid: app.processIdentifier(),
        bundle_id: app
            .bundleIdentifier()
            .map(|id| id.to_string())
            .unwrap_or_else(|| UNKNOWN_BUNDLE_ID.to_owned()),
    })
}

/// The frontmost app, asked on the main thread. The main run loop is free,
/// so the answer is current (the spike had to spin the run loop by hand).
pub fn frontmost(app: &AppHandle) -> Result<Option<Target>, MainThreadError> {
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
    target: &Target,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn target(pid: i32, bundle_id: &str) -> Target {
        Target {
            pid,
            bundle_id: bundle_id.to_owned(),
        }
    }

    #[test]
    fn targets_are_the_same_app_when_their_pids_match() {
        let a = target(42, "com.example.editor");
        assert!(a.same_as(&target(42, UNKNOWN_BUNDLE_ID)));
        assert!(!a.same_as(&target(43, "com.example.editor")));
    }

    #[test]
    fn the_log_names_keep_the_old_line_format() {
        let a = target(42, "com.example.editor");
        assert_eq!(a.log_name(), "com.example.editor");
        assert_eq!(a.log_label(), "com.example.editor pid=42");
    }
}
