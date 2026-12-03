//! 「何も選んでいないときは、入力欄の全文を修正する」: after Cmd+C found no
//! selection, select the focused text field's whole text (Cmd+A) and copy
//! it. Cmd+A is sent only when the Accessibility API says the focused
//! element is a text field (see `crate::select_all`).
//!
//! The clipboard snapshot is the one taken before the first Cmd+C (Cmd+A
//! does not touch the clipboard). Taking a new one here could save a late
//! result of the first Cmd+C as the "original" clipboard.

use std::thread::sleep;
use std::time::Duration;

use tauri::AppHandle;

use super::capture::{copy_into, ensure_still_frontmost};
use super::guard::RestoreGuard;
use super::Outcome;
use crate::config::Config;
use crate::log;
use crate::platform::os::apps::AppRef;
use crate::platform::os::{focus, keys};
use crate::platform::Shortcut;
use crate::select_all::{self, EmptyAction, Refusal};
use crate::transform::char_count;

/// Gives the app a moment to apply Cmd+A before Cmd+C.
const SELECT_ALL_SETTLE: Duration = Duration::from_millis(50);

/// The whole text of the focused field and the changeCount after the copy.
/// `Err` carries the outcome; a refusal holds the reason for the window.
/// After any failure past Cmd+A, the selection is undone (→).
pub fn copy_whole_field(
    app: &AppHandle,
    config: &Config,
    target: &AppRef,
    guard: &mut RestoreGuard,
    baseline: isize,
) -> Result<(String, isize), Outcome> {
    let focus = focus::focused_element(target.pid);
    let kind = select_all::classify_focus(&focus);
    // The role names a kind of element (e.g. AXTextArea), never its text.
    log::line(&format!(
        "select-all: focused role={} secure_input={} kind={kind:?}",
        focus::loggable_role(focus.platform_role.as_deref()),
        focus.secure_input
    ));
    match select_all::after_no_selection(true, kind) {
        EmptyAction::SelectAll => {}
        EmptyAction::Refuse(refusal) => return Err(Outcome::WholeFieldRefused(refusal)),
        EmptyAction::NoSelection => return Err(Outcome::NoSelection),
    }
    ensure_still_frontmost(app, target, "before Cmd+A")?;
    if let Err(error) = keys::send(Shortcut::SelectAll) {
        log::line(&format!("select-all skipped: {error}"));
        return Err(Outcome::Aborted("could not post Cmd+A"));
    }
    sleep(SELECT_ALL_SETTLE);
    // Cmd+C goes to whatever is frontmost: still the field we selected?
    ensure_still_frontmost(app, target, "before Cmd+C after Cmd+A")?;
    let copied = copy_into(config, guard, baseline).and_then(|(text, count)| {
        select_all::check_length(char_count(&text))
            .map(|()| (text, count))
            .map_err(Outcome::WholeFieldRefused)
    });
    match copied {
        Ok((text, count)) => {
            log::line(&format!("select-all: copied chars={}", char_count(&text)));
            Ok((text, count))
        }
        Err(outcome) => {
            deselect(app, target);
            Err(match outcome {
                // Cmd+A then Cmd+C gave nothing: the field is empty.
                Outcome::NoSelection => Outcome::WholeFieldRefused(Refusal::Empty),
                other => other,
            })
        }
    }
}

/// Undoes the whole-field selection with →, so the next keystroke cannot
/// replace the whole text. Only if the target is still frontmost: the key
/// must not land in another app.
pub fn deselect(app: &AppHandle, target: &AppRef) {
    if ensure_still_frontmost(app, target, "before → (deselect)").is_err() {
        return;
    }
    match keys::send(Shortcut::Collapse) {
        Ok(()) => log::line("select-all: selection undone (→)"),
        Err(error) => log::line(&format!("select-all: deselect failed: {error}")),
    }
}
