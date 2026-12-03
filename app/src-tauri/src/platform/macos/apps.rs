//! Frontmost-app tracking, re-activation and the permission check.

use std::thread::sleep;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
};
use tauri::AppHandle;

use super::main_thread::{on_main, MainThreadError};
use crate::platform::Refocused;

const UNKNOWN_BUNDLE_ID: &str = "<unknown>";
/// Pause between frontmost checks while waiting for a focus change.
const FRONTMOST_POLL: Duration = Duration::from_millis(10);
/// Longest [`return_focus`] waits for the target to be frontmost again.
pub const REFOCUS_TIMEOUT: Duration = Duration::from_millis(1_000);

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
pub enum RefocusError {
    NotRunning,
    FocusTimeout { activate_accepted: bool },
    MainThread(MainThreadError),
}

impl std::fmt::Display for RefocusError {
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

/// Whether nogoji may send keys to other apps at all, before any target is
/// known. macOS: Accessibility trust, without which synthetic key events
/// silently go nowhere.
pub fn input_permitted() -> bool {
    unsafe { objc2_application_services::AXIsProcessTrusted() }
}

/// Why one target cannot be driven. macOS has no such reason (the one
/// permission is checked by [`input_permitted`]), so this has no values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {}

impl TargetRefusal {
    /// The message for the window.
    pub fn message(self) -> &'static str {
        match self {}
    }
}

/// Whether `target` can be driven, checked before the clipboard is touched
/// or a key is sent. Always yes on macOS: nothing is asked, nothing logged.
pub fn can_drive(_target: &Target) -> Result<(), TargetRefusal> {
    Ok(())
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

/// Hands focus back to `target` and waits (up to [`REFOCUS_TIMEOUT`]) until
/// it is frontmost again. The caller hides nogoji's window first.
pub fn return_focus(app: &AppHandle, target: &Target) -> Result<Refocused, RefocusError> {
    reactivate_and_wait(app, target, REFOCUS_TIMEOUT)
}

fn reactivate_and_wait(
    app: &AppHandle,
    target: &Target,
    timeout: Duration,
) -> Result<Refocused, RefocusError> {
    let started = Instant::now();
    let pid = target.pid;
    let activate_accepted = on_main(app, move |mtm| request_activation(mtm, pid))
        .map_err(RefocusError::MainThread)?
        .ok_or(RefocusError::NotRunning)?;
    loop {
        let current = frontmost(app).map_err(RefocusError::MainThread)?;
        if current.is_some_and(|current| current.pid == pid) {
            return Ok(Refocused {
                waited: started.elapsed(),
                activate_accepted,
            });
        }
        if started.elapsed() >= timeout {
            return Err(RefocusError::FocusTimeout { activate_accepted });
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
