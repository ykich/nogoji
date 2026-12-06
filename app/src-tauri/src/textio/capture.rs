//! Reads the selection: snapshot the clipboard, send Cmd+C, wait for the copy.

use std::thread::sleep;
use std::time::{Duration, Instant};

use tauri::AppHandle;

use super::clipboard::Clipboard;
use super::guard::RestoreGuard;
use super::{millis, recheck_can_drive, whole_field, Outcome};
use crate::config::Config;
use crate::log;
use crate::platform::os::{
    self, CallError, ClipboardCallError, ClipboardSnapshot, FocusedField, Target, TargetRefusal,
};
use crate::platform::{ChangeCount, Shortcut, TextRead};
use crate::transform::char_count;

const COPY_POLL: Duration = Duration::from_millis(10);
/// changeCount must stay still for this long before we trust it: apps may
/// write to the pasteboard in several steps (clear, then add types).
const COPY_SETTLE: Duration = Duration::from_millis(30);
const COPY_SETTLE_MAX_ROUNDS: u32 = 10;
/// After the copy timeout, slow apps get this much longer. A copy arriving in
/// this window is not used, but the original clipboard is put back.
const COPY_LATE_GRACE: Duration = Duration::from_millis(200);

/// Longest the copy step can take with `copy_timeout`: the timeout, the late
/// grace, and two full settle waits (one in the loop, one after it).
pub fn copy_wait_limit(copy_timeout: Duration) -> Duration {
    copy_timeout + COPY_LATE_GRACE + COPY_SETTLE * (2 * COPY_SETTLE_MAX_ROUNDS)
}

const ABORT_MAIN_THREAD: Outcome = Outcome::Aborted("main thread unavailable");
const ABORT_CLIPBOARD_BUSY: Outcome = Outcome::Aborted("clipboard busy");

/// The selected text, plus what is needed to paste back and clean up.
pub struct Captured {
    /// The app the text was copied from.
    pub target: Target,
    pub text: String,
    /// changeCount right after the copy settled.
    pub change_count: ChangeCount,
    /// Restores the original clipboard when dropped.
    pub guard: RestoreGuard,
    /// nogoji selected the whole field (Cmd+A); undo it if nothing is pasted.
    pub selected_all: bool,
    /// The input field in focus at the copy, checked again before Cmd+V
    /// (see `textio::field`). `None` when it could not be read.
    pub field_at_copy: Option<FocusedField>,
}

struct Copied {
    /// `None` when the pasteboard changed but holds no plain text.
    text: Option<String>,
    change_count: ChangeCount,
}

enum CopyWait {
    /// changeCount never moved: nothing was selected.
    Unchanged,
    /// The app copied the current line because nothing was selected (see
    /// `TextRead::from_empty_selection`); holds the settled changeCount.
    LineCopy(ChangeCount),
    /// The copy landed only after the timeout; holds the settled changeCount.
    Late(ChangeCount),
    /// The clipboard moved, but who wrote it refuses the copy (see
    /// `TextRead::refused`). The clipboard stays as it is: the guard is not
    /// armed for this write, so nothing is put back over it.
    Refused(TargetRefusal),
    Copied(Copied),
}

/// What the guard should expect after the copy wait failed half-way: the
/// pasteboard moved, so restore it (`Some`); or it did not, so leave it.
fn expectation_after_failed_wait(
    baseline: ChangeCount,
    current: ChangeCount,
) -> Option<ChangeCount> {
    (current != baseline).then_some(current)
}

pub(super) fn main_thread_failed(error: CallError) -> Outcome {
    log_flow_aborted(&error);
    ABORT_MAIN_THREAD
}

/// A clipboard call did not complete: another app held the clipboard
/// (`busy`), or the call itself failed.
fn clipboard_outcome(busy: bool) -> Outcome {
    if busy {
        ABORT_CLIPBOARD_BUSY
    } else {
        ABORT_MAIN_THREAD
    }
}

pub(super) fn clipboard_failed(error: ClipboardCallError) -> Outcome {
    log_flow_aborted(&error);
    clipboard_outcome(error.is_busy())
}

fn log_flow_aborted(error: &dyn std::fmt::Display) {
    log::line(&format!("flow aborted: {error}"));
}

/// Runs the capture half of the flow. `Err` carries the outcome when there
/// is nothing to proofread; the clipboard is already back to normal then.
pub fn capture(app: &AppHandle, config: &Config) -> Result<Captured, Outcome> {
    let target = frontmost_target(app)?;
    // Before the clipboard is touched or a key is sent.
    os::can_drive(&target).map_err(Outcome::TargetRefused)?;
    match os::wait_keys_released(os::KEY_RELEASE_TIMEOUT) {
        Ok(waited) => log::line(&format!("keys-released ms={}", millis(waited))),
        Err(error) => {
            log::line(&format!("copy skipped: {error}"));
            return Err(Outcome::Aborted("keys not released before copy"));
        }
    }
    // Before the snapshot: the lookup may wait for a slow app, and the
    // snapshot and Cmd+C should follow the frontmost check closely.
    let field_at_copy = read_field_at_copy(&target);
    // Snapshot as late as possible (right before Cmd+C), so anything written
    // while we waited for the keys is part of the snapshot, not mistaken for
    // the selection.
    let clipboard = Clipboard::new(app);
    let snapshot = take_snapshot(&clipboard)?;
    // Cmd+C goes to whatever is frontmost: make sure it is still the target.
    ensure_still_frontmost(app, &target, "before Cmd+C")?;
    let baseline = snapshot.change_count();
    // Returning `Err` from here on drops the guard, which restores the
    // clipboard (only if it was changed).
    let mut guard = RestoreGuard::new(clipboard, snapshot);
    let (text, change_count, selected_all) = copy_text(app, config, &target, &mut guard, baseline)?;
    // The text must come from the app we will paste into.
    if let Err(outcome) = ensure_still_frontmost(app, &target, "after copy") {
        if selected_all {
            whole_field::deselect(app, &target);
        }
        return Err(outcome);
    }
    Ok(Captured {
        target,
        text,
        change_count,
        guard,
        selected_all,
        field_at_copy,
    })
}

/// The input field in focus before Cmd+C. Logs whether it was read and its
/// role name, never its value or title.
fn read_field_at_copy(target: &Target) -> Option<FocusedField> {
    let step = Instant::now();
    let field = os::focused_field(target);
    let state = match &field {
        Some(field) => format!("readable role={}", os::loggable_role(field.role())),
        None => "unreadable".to_owned(),
    };
    log::line(&format!(
        "field_at_copy={state} ms={}",
        millis(step.elapsed())
    ));
    field
}

/// Takes the snapshot and checks that it can be put back whole. Nothing has
/// been written to the clipboard yet, so stopping here leaves it untouched.
fn take_snapshot(clipboard: &Clipboard) -> Result<ClipboardSnapshot, Outcome> {
    let step = Instant::now();
    let snapshot = clipboard.snapshot().map_err(clipboard_failed)?;
    log::line(&format!(
        "snapshot ms={} change_count={} {}",
        millis(step.elapsed()),
        snapshot.change_count(),
        snapshot.describe()
    ));
    let lost = snapshot.lost_formats();
    snapshot_verdict(&lost).inspect_err(|_| {
        // Format names only, never content.
        log::line(&format!(
            "copy skipped: clipboard snapshot incomplete, lost={} formats={lost:?}",
            lost.len()
        ));
    })?;
    Ok(snapshot)
}

/// A snapshot that lost any format's data would put back only part of the
/// user's clipboard: stop before Cmd+C instead.
fn snapshot_verdict(lost_formats: &[String]) -> Result<(), Outcome> {
    if lost_formats.is_empty() {
        Ok(())
    } else {
        Err(Outcome::SnapshotIncomplete)
    }
}

/// The selection, or with the select-all option and nothing selected, the
/// whole text field (reusing the snapshot taken before the first Cmd+C).
/// The flag says whether nogoji selected the whole field.
fn copy_text(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    guard: &mut RestoreGuard,
    baseline: ChangeCount,
) -> Result<(String, ChangeCount, bool), Outcome> {
    match copy_into(config, target, guard, baseline) {
        Ok((text, count)) => Ok((text, count, false)),
        Err(Outcome::NoSelection) if config.select_all_when_empty => {
            let baseline = whole_field_baseline(guard.expected(), baseline);
            whole_field::copy_whole_field(app, config, target, guard, baseline)
                .map(|(text, count)| (text, count, true))
        }
        Err(outcome) => Err(outcome),
    }
}

/// The changeCount the whole-field copy waits to move from. After a line
/// copy the clipboard has already moved (the guard expects that count):
/// waiting from the snapshot's count would read the line again.
fn whole_field_baseline(expected: Option<ChangeCount>, baseline: ChangeCount) -> ChangeCount {
    expected.unwrap_or(baseline)
}

/// Sends Cmd+C and waits for the selection. `guard` holds the snapshot
/// taken before the first Cmd+C (`baseline` is its changeCount); it is armed
/// whenever the pasteboard is known (or likely) to have changed.
pub(super) fn copy_into(
    config: &Config,
    target: &Target,
    guard: &mut RestoreGuard,
    baseline: ChangeCount,
) -> Result<(String, ChangeCount), Outcome> {
    // No key is sent on a refusal here, and the guard is left as it is:
    // unarmed on the first copy, armed if a line copy already moved the
    // clipboard (it then still puts the snapshot back).
    recheck_can_drive(target, "before Cmd+C")?;
    if let Err(error) = os::send(Shortcut::Copy) {
        log::line(&format!("copy skipped: {error}"));
        return Err(Outcome::Aborted("could not post Cmd+C"));
    }
    let waited = match wait_for_copy(guard.clipboard(), baseline, config.copy_timeout) {
        Ok(waited) => waited,
        Err(error) => {
            arm_after_failed_wait(guard, baseline);
            return Err(clipboard_failed(error));
        }
    };
    selection_from(waited, guard)
}

/// The wait failed half-way (main thread did not answer). If the pasteboard
/// moved meanwhile, arm the guard so the drop puts the original back.
fn arm_after_failed_wait(guard: &mut RestoreGuard, baseline: ChangeCount) {
    match guard.clipboard().change_count() {
        Ok(current) => {
            if let Some(expected) = expectation_after_failed_wait(baseline, current) {
                guard.expect(expected);
            }
        }
        Err(error) => log::line(&format!("restore not armed: {error}")),
    }
}

/// Aborts the capture if another app came to the front.
pub(super) fn ensure_still_frontmost(
    app: &AppHandle,
    target: &Target,
    stage: &str,
) -> Result<(), Outcome> {
    match os::frontmost(app) {
        Ok(Some(current)) if current.same_as(target) => Ok(()),
        Ok(current) => {
            log::line(&format!(
                "copy aborted ({stage}): frontmost is now {}",
                current.map_or_else(|| "<unknown>".to_owned(), |app| app.log_name().to_owned())
            ));
            Err(Outcome::Aborted("frontmost app changed during copy"))
        }
        Err(error) => Err(main_thread_failed(error)),
    }
}

/// Arms the guard as soon as the pasteboard is known to have changed.
/// Returning `Err` drops the guard in `capture`, which restores the clipboard.
fn selection_from(
    waited: CopyWait,
    guard: &mut RestoreGuard,
) -> Result<(String, ChangeCount), Outcome> {
    let (expect, selection) = selection_verdict(waited);
    if let Some(change_count) = expect {
        guard.expect(change_count);
    }
    selection
}

/// The changeCount the guard must expect (`None`: the pasteboard never
/// changed, so leave it completely untouched) and the selection.
fn selection_verdict(
    waited: CopyWait,
) -> (Option<ChangeCount>, Result<(String, ChangeCount), Outcome>) {
    match waited {
        CopyWait::Unchanged => (None, Err(Outcome::NoSelection)),
        // Nothing was selected either; but the line is on the clipboard
        // now, not the user's content, so the snapshot goes back.
        CopyWait::LineCopy(change_count) => (Some(change_count), Err(Outcome::NoSelection)),
        CopyWait::Late(change_count) => (
            Some(change_count),
            Err(Outcome::Aborted("copy arrived after timeout")),
        ),
        // Not armed for the refused write: the other program's content is
        // never overwritten by the snapshot. (A guard armed by an earlier
        // line copy sees the count moved past it and skips the restore.)
        CopyWait::Refused(refusal) => (None, Err(Outcome::TargetRefused(refusal))),
        CopyWait::Copied(copied) => (
            Some(copied.change_count),
            copied
                .text
                .map(|text| (text, copied.change_count))
                .ok_or(Outcome::NonTextSelection),
        ),
    }
}

/// What one read of the settled clipboard means; `None` while there is
/// nothing to act on yet (it moved again, or holds no text so far).
fn read_verdict(read: TextRead, settled: ChangeCount) -> Option<CopyWait> {
    if read.change_count != settled {
        return None;
    }
    if let Some(refusal) = read.refused {
        return Some(CopyWait::Refused(refusal));
    }
    if read.from_empty_selection {
        return Some(CopyWait::LineCopy(settled));
    }
    read.text.map(|text| {
        CopyWait::Copied(Copied {
            text: Some(text),
            change_count: settled,
        })
    })
}

/// The app in front, unless it is nogoji itself.
pub fn frontmost_target(app: &AppHandle) -> Result<Target, Outcome> {
    let Some(target) = os::frontmost(app).map_err(main_thread_failed)? else {
        return Err(Outcome::Aborted("frontmost app unknown"));
    };
    log::line(&format!("hotkey frontmost={}", target.log_label()));
    if target.is_self() {
        // e.g. the hotkey was pressed in nogoji's own settings window.
        return Err(Outcome::Aborted("frontmost app is nogoji itself"));
    }
    Ok(target)
}

/// Waits until changeCount has stopped moving and returns it.
fn settle_change_count(clipboard: &Clipboard) -> Result<ChangeCount, ClipboardCallError> {
    let mut count = clipboard.change_count()?;
    for _ in 0..COPY_SETTLE_MAX_ROUNDS {
        sleep(COPY_SETTLE);
        let now = clipboard.change_count()?;
        if now == count {
            break;
        }
        count = now;
    }
    Ok(count)
}

/// Polls for the result of Cmd+C. The check runs once more after the last
/// sleep, and again after a grace period, so a slow copy is not left behind
/// in the clipboard unnoticed.
fn wait_for_copy(
    clipboard: &Clipboard,
    baseline: ChangeCount,
    timeout: Duration,
) -> Result<CopyWait, ClipboardCallError> {
    let started = Instant::now();
    let mut changed = false;
    loop {
        if clipboard.change_count()? != baseline {
            changed = true;
            let count = settle_change_count(clipboard)?;
            // Only accept a read made while the pasteboard was stable.
            if let Some(waited) = read_verdict(clipboard.read_text()?, count) {
                return Ok(log_wait(waited, started.elapsed()));
            }
        }
        if started.elapsed() >= timeout {
            break;
        }
        sleep(COPY_POLL);
    }
    if changed {
        let count = settle_change_count(clipboard)?;
        let waited = verdict_after_timeout(clipboard.read_text()?, count);
        return Ok(log_wait(waited, started.elapsed()));
    }
    wait_for_late_copy(clipboard, baseline, timeout, started)
}

/// The clipboard moved but gave no text before the timeout: a copy
/// without text, which arms the restore; unless a read at the settled
/// count refuses it, so the restore never goes over what the other
/// program wrote.
fn verdict_after_timeout(read: TextRead, settled: ChangeCount) -> CopyWait {
    match read_verdict(read, settled) {
        Some(CopyWait::Refused(refusal)) => CopyWait::Refused(refusal),
        _ => CopyWait::Copied(Copied {
            text: None,
            change_count: settled,
        }),
    }
}

fn wait_for_late_copy(
    clipboard: &Clipboard,
    baseline: ChangeCount,
    timeout: Duration,
    started: Instant,
) -> Result<CopyWait, ClipboardCallError> {
    sleep(COPY_LATE_GRACE);
    if clipboard.change_count()? != baseline {
        let count = settle_change_count(clipboard)?;
        log::line(&format!(
            "copy: LATE, changed only after {} ms (timeout {} ms), change_count={count}",
            millis(started.elapsed()),
            millis(timeout)
        ));
        return Ok(CopyWait::Late(count));
    }
    log::line(&format!(
        "copy: changeCount unchanged after {} ms (timeout {} ms + grace)",
        millis(started.elapsed()),
        millis(timeout)
    ));
    Ok(CopyWait::Unchanged)
}

/// Logs how the wait ended (counts only, never text) and passes it on.
fn log_wait(waited: CopyWait, elapsed: Duration) -> CopyWait {
    match &waited {
        CopyWait::Copied(copied) => {
            let chars = copied.text.as_deref().map(char_count);
            log::line(&format!(
                "copy ms={} change_count={} chars={chars:?}",
                millis(elapsed),
                copied.change_count
            ));
        }
        CopyWait::LineCopy(change_count) => log::line(&format!(
            "copy was a line copy (empty selection); treated as no selection ms={} change_count={change_count}",
            millis(elapsed)
        )),
        CopyWait::Refused(refusal) => log::line(&format!(
            "copy refused: {refusal:?} ms={}; the clipboard is left as written",
            millis(elapsed)
        )),
        CopyWait::Unchanged | CopyWait::Late(_) => {}
    }
    waited
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_wait_restores_only_when_the_pasteboard_moved() {
        assert_eq!(expectation_after_failed_wait(7, 7), None);
        assert_eq!(expectation_after_failed_wait(7, 8), Some(8));
        assert_eq!(expectation_after_failed_wait(7, 12), Some(12));
    }

    #[test]
    fn a_busy_clipboard_is_told_apart_from_a_failed_call() {
        assert_eq!(clipboard_outcome(true), Outcome::Aborted("clipboard busy"));
        // A failed call keeps today's outcome.
        assert_eq!(clipboard_outcome(false), ABORT_MAIN_THREAD);
    }

    #[test]
    fn a_snapshot_that_lost_data_stops_the_flow_before_the_copy() {
        assert_eq!(snapshot_verdict(&[]), Ok(()));
        assert_eq!(
            snapshot_verdict(&["CF_DIB".to_owned()]),
            Err(Outcome::SnapshotIncomplete)
        );
        let message = super::super::SNAPSHOT_INCOMPLETE_MESSAGE;
        assert!(message.contains("クリップボード"), "{message}");
        assert!(message.contains("修正しませんでした。"), "{message}");
        assert!(message.ends_with("もう一度お試しください。"), "{message}");
        assert!(!message.contains('\n'), "{message}");
    }

    fn read(text: Option<&str>, change_count: ChangeCount, line_copy: bool) -> TextRead {
        TextRead {
            text: text.map(str::to_owned),
            change_count,
            from_empty_selection: line_copy,
            refused: None,
        }
    }

    fn verdict_of(read: TextRead, settled: ChangeCount) -> Option<String> {
        read_verdict(read, settled).map(|waited| match waited {
            CopyWait::Unchanged => "unchanged".to_owned(),
            CopyWait::LineCopy(count) => format!("line {count}"),
            CopyWait::Late(count) => format!("late {count}"),
            CopyWait::Refused(refusal) => format!("refused {refusal:?}"),
            CopyWait::Copied(copied) => {
                format!("copied {} {:?}", copied.change_count, copied.text)
            }
        })
    }

    /// Windows only: macOS has no refusal to build.
    #[cfg(windows)]
    #[test]
    fn a_copy_written_by_another_program_is_refused_and_left_alone() {
        let refused = |text: Option<&str>, change_count, line_copy| TextRead {
            refused: Some(TargetRefusal::OtherWriter),
            ..read(text, change_count, line_copy)
        };
        // Refused whatever it holds: text, a line-copy marker, or nothing.
        for (text, line_copy) in [
            (Some("選んだ文"), false),
            (Some("x\n"), true),
            (None, false),
        ] {
            assert_eq!(
                verdict_of(refused(text, 8, line_copy), 8),
                Some("refused OtherWriter".to_owned())
            );
        }
        // Still moving: keep waiting, as for any read.
        assert_eq!(verdict_of(refused(Some("x"), 9, false), 8), None);
        // The guard is not armed, so the other program's content stays.
        assert_eq!(
            outcome_of(CopyWait::Refused(TargetRefusal::OtherWriter)),
            (
                None,
                Err(Outcome::TargetRefused(TargetRefusal::OtherWriter))
            )
        );
        // Past the timeout too: refused at the settled count, not armed.
        assert_eq!(
            outcome_of(verdict_after_timeout(refused(None, 8, false), 8)),
            (
                None,
                Err(Outcome::TargetRefused(TargetRefusal::OtherWriter))
            )
        );
        // Refused only at the settled count: a read still moving is not.
        assert_eq!(
            outcome_of(verdict_after_timeout(refused(None, 9, false), 8)),
            (Some(8), Err(Outcome::NonTextSelection))
        );
    }

    /// Past the timeout without a refusal it stays what it was: a copy
    /// without text, which arms the restore.
    #[test]
    fn past_the_timeout_a_moved_clipboard_is_a_copy_without_text() {
        for (text, count, line_copy) in [(None, 8, false), (Some("x"), 8, false), (None, 9, true)] {
            assert_eq!(
                outcome_of(verdict_after_timeout(read(text, count, line_copy), 8)),
                (Some(8), Err(Outcome::NonTextSelection))
            );
        }
    }

    #[test]
    fn a_line_copy_is_not_taken_as_a_selection() {
        assert_eq!(
            verdict_of(read(Some("let x = 1;\n"), 8, true), 8),
            Some("line 8".to_owned())
        );
        assert_eq!(
            verdict_of(read(Some("選んだ文"), 8, false), 8),
            Some("copied 8 Some(\"選んだ文\")".to_owned())
        );
        // Read while the pasteboard was still moving: keep waiting.
        assert_eq!(verdict_of(read(Some("x"), 9, true), 8), None);
        assert_eq!(verdict_of(read(Some("x"), 9, false), 8), None);
        // No text yet, and no marker: keep waiting.
        assert_eq!(verdict_of(read(None, 8, false), 8), None);
    }

    #[test]
    fn the_whole_field_copy_waits_from_where_a_line_copy_left_the_clipboard() {
        // Nothing was copied: wait from the snapshot's count.
        assert_eq!(whole_field_baseline(None, 7), 7);
        // A line copy moved it to 8: wait from 8, or the line is read again.
        assert_eq!(whole_field_baseline(Some(8), 7), 8);
    }

    fn outcome_of(waited: CopyWait) -> (Option<ChangeCount>, Result<ChangeCount, Outcome>) {
        let (expect, selection) = selection_verdict(waited);
        (expect, selection.map(|(_, count)| count))
    }

    #[test]
    fn a_line_copy_ends_like_no_selection_but_the_snapshot_goes_back() {
        // Same outcome as a copy that never happened, so the whole-field
        // path (or NoSelection) follows...
        assert_eq!(
            outcome_of(CopyWait::Unchanged),
            (None, Err(Outcome::NoSelection))
        );
        // ...but the line is on the clipboard now: the guard must restore.
        assert_eq!(
            outcome_of(CopyWait::LineCopy(8)),
            (Some(8), Err(Outcome::NoSelection))
        );
        let copied = CopyWait::Copied(Copied {
            text: Some("文".to_owned()),
            change_count: 9,
        });
        assert_eq!(outcome_of(copied), (Some(9), Ok(9)));
        let non_text = CopyWait::Copied(Copied {
            text: None,
            change_count: 9,
        });
        assert_eq!(
            outcome_of(non_text),
            (Some(9), Err(Outcome::NonTextSelection))
        );
    }
}
