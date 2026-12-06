//! Writes the result back: transient clipboard write, then Cmd+V.

use std::thread::sleep;
use std::time::Instant;

use tauri::AppHandle;

use super::field::{check_field, check_log_line};
use super::guard::RestoreGuard;
use super::{millis, recheck_can_drive, Outcome, PasteAbort};
use crate::config::Config;
use crate::log;
use crate::platform::os::{self, FocusedField, Target};
use crate::platform::Shortcut;

const ABORT_FRONTMOST_CHANGED: Outcome = Outcome::PasteAborted(PasteAbort::FrontmostChanged);
const ABORT_MAIN_THREAD: Outcome = Outcome::PasteAborted(PasteAbort::MainThread);

/// Confirms the app we copied from is still frontmost, so the paste cannot
/// land in another app.
fn ensure_frontmost(app: &AppHandle, target: &Target, stage: &'static str) -> Result<(), Outcome> {
    match os::frontmost(app) {
        Ok(Some(current)) if current.same_as(target) => Ok(()),
        Ok(Some(current)) => {
            log::line(&format!(
                "paste skipped ({stage}): frontmost is now {}",
                current.log_label()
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

/// Is the input field in focus still `field_at_copy`? Waits a little for
/// focus to come back (see `textio::field`). Logs one line per paste with
/// the result, the role names at the copy and now, and the wait; never
/// text, values or titles.
fn ensure_same_field(
    target: &Target,
    field_at_copy: Option<&FocusedField>,
) -> Result<(), PasteAbort> {
    let started = Instant::now();
    let mut now_role = None;
    let check = check_field(
        field_at_copy,
        |field| {
            let look = os::same_field(target, field);
            now_role = look.role;
            look.matched
        },
        || started.elapsed(),
        sleep,
    );
    log::line(&check_log_line(
        check,
        &os::loggable_role(field_at_copy.and_then(FocusedField::role)),
        &os::loggable_role(now_role.as_deref()),
        millis(started.elapsed()),
    ));
    check.abort().map_or(Ok(()), Err)
}

/// Pastes `output` into `target`. The guard is told every changeCount this
/// produces, so dropping it afterwards restores the original clipboard;
/// unless the input field may be another one than at the copy
/// (`field_at_copy`): then nothing is pasted and `output` stays on the
/// clipboard for the user to paste by hand.
pub fn paste(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    output: &str,
    field_at_copy: Option<&FocusedField>,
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
            return Outcome::PasteAborted(PasteAbort::clipboard_failed(error.is_busy()));
        }
    };
    guard.expect(written_count);
    // An app switch is not a field change: it gives FrontmostChanged, which
    // restores the clipboard, before and (for a switch during the wait)
    // after the field check.
    if let Err(outcome) = ensure_frontmost(app, target, "before field check") {
        return outcome;
    }
    // With `output` already on the clipboard, so it can stay there. Before
    // the last two checks, which must stay right next to Cmd+V.
    if let Err(abort) = ensure_same_field(target, field_at_copy) {
        if let Err(outcome) = ensure_frontmost(app, target, "after field check") {
            return outcome;
        }
        if abort.keeps_clipboard() {
            guard.keep_clipboard();
        }
        return Outcome::PasteAborted(abort);
    }
    if let Err(outcome) = ensure_frontmost(app, target, "before Cmd+V") {
        return outcome;
    }
    // The focus may have moved while the window was open (e.g. to a
    // password field). The guard is armed: dropping it restores.
    if let Err(outcome) = recheck_can_drive(target, "before Cmd+V") {
        return outcome;
    }
    if let Err(error) = os::send(Shortcut::Paste) {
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
