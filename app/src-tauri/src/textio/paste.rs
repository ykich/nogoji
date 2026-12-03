//! Writes the result back: transient clipboard write, then Cmd+V.

use std::thread::sleep;
use std::time::Instant;

use tauri::AppHandle;

use super::guard::RestoreGuard;
use super::{millis, Outcome, PasteAbort};
use crate::config::Config;
use crate::log;
use crate::platform::os::apps::{self, AppRef};
use crate::platform::os::keys;
use crate::platform::Shortcut;

const ABORT_FRONTMOST_CHANGED: Outcome = Outcome::PasteAborted(PasteAbort::FrontmostChanged);
const ABORT_MAIN_THREAD: Outcome = Outcome::PasteAborted(PasteAbort::MainThread);

/// Confirms the app we copied from is still frontmost, so the paste cannot
/// land in another app.
fn ensure_frontmost(app: &AppHandle, target: &AppRef, stage: &'static str) -> Result<(), Outcome> {
    match apps::frontmost(app) {
        Ok(Some(current)) if current.pid == target.pid => Ok(()),
        Ok(Some(current)) => {
            log::line(&format!(
                "paste skipped ({stage}): frontmost is now {} pid={}",
                current.bundle_id, current.pid
            ));
            Err(ABORT_FRONTMOST_CHANGED)
        }
        Ok(None) => {
            log::line(&format!("paste skipped ({stage}): frontmost app unknown"));
            Err(ABORT_FRONTMOST_CHANGED)
        }
        Err(error) => {
            log::line(&format!("paste skipped ({stage}): {error}"));
            Err(ABORT_MAIN_THREAD)
        }
    }
}

/// Pastes `output` into `target`. The guard is told every changeCount this
/// produces, so dropping it afterwards restores the original clipboard.
pub fn paste(
    app: &AppHandle,
    config: &Config,
    target: &AppRef,
    output: &str,
    guard: &mut RestoreGuard,
) -> Outcome {
    let step = Instant::now();
    if let Err(outcome) = ensure_frontmost(app, target, "before write") {
        return outcome;
    }
    let written_count = match guard.clipboard().write_transient(output.to_owned()) {
        Ok(Ok(count)) => count,
        Ok(Err(failed)) => {
            log::line(&format!("paste skipped: {}", failed.error));
            // The failed write may already have cleared the pasteboard.
            guard.expect(failed.change_count);
            return Outcome::PasteAborted(PasteAbort::WriteFailed);
        }
        Err(error) => {
            // Unknown whether the write happened. The guard keeps its old
            // expectation: if the count moved, the restore is skipped.
            log::line(&format!("paste skipped: {error}"));
            return ABORT_MAIN_THREAD;
        }
    };
    guard.expect(written_count);
    if let Err(outcome) = ensure_frontmost(app, target, "before Cmd+V") {
        return outcome;
    }
    if let Err(error) = keys::send(Shortcut::Paste) {
        log::line(&format!("paste skipped: {error}"));
        return Outcome::PasteAborted(PasteAbort::KeyPostFailed);
    }
    sleep(config.restore_delay);
    log::line(&format!(
        "paste ms={} change_count={written_count} restore_delay_ms={}",
        millis(step.elapsed()),
        millis(config.restore_delay)
    ));
    Outcome::Pasted
}
