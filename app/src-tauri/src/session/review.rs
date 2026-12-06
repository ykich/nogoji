//! From 「準備しています…」 / 「修正しています…」 to the user's decision.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use tauri::{AppHandle, Manager};

use super::record::{record_and_paste, RecordContext};
use super::{
    apply, close, controller, set_view, show_message, show_notice, undo_select_all, Recording,
    SessionMsg, View,
};
use crate::config::Config;
use crate::diffview::{self, DiffView};
use crate::engine::{Engine, Job, JobError, JobEvent, Proofread};
use crate::engine_state::{EngineStatus, MESSAGE_STOPPED};
use crate::log;
use crate::platform::os::Target;
use crate::platform::ChangeCount;
use crate::state::{Effect, Event};
use crate::textio::capture::Captured;
use crate::textio::guard::RestoreGuard;
use crate::textio::{paste_refused_message, Outcome};
use crate::transform::char_count;

enum Decision {
    Apply,
    /// 「手で修正する」 with the user's corrected text.
    Record(String, Recording),
    Cancel,
}

enum Output {
    Done(Proofread),
    Cancelled,
    /// A Japanese reason for the window.
    Failed(String),
}

/// The view to show while the job waits: the worker may still be loading.
pub(super) fn waiting_view(app: &AppHandle) -> View {
    match app.state::<Engine>().status() {
        EngineStatus::Loading => View::Preparing,
        _ => View::Processing,
    }
}

/// `captured.guard` is dropped when this returns (or earlier when nothing
/// will be pasted), which restores the original clipboard.
pub(super) fn review(
    app: &AppHandle,
    config: &Config,
    captured: Captured,
    receiver: &Receiver<SessionMsg>,
    sender: &Sender<SessionMsg>,
) -> Outcome {
    let Captured {
        target,
        text,
        change_count,
        guard,
        selected_all,
        field_at_copy,
    } = captured;
    {
        let state = controller(app);
        let mut inner = state.lock();
        inner.selected_all = selected_all;
        inner.field_at_copy = field_at_copy;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    if !submit(app, &text, &cancel, sender) {
        return problem(app, &target, guard, receiver, MESSAGE_STOPPED);
    }
    match wait_for_output(app, receiver) {
        Output::Done(proofread) => {
            let pending = Pending {
                target,
                original: text,
                proofread,
                count_after_copy: change_count,
                guard,
            };
            decide(app, config, pending, receiver)
        }
        Output::Cancelled => {
            // The worker drops the job at its next check.
            cancel.store(true, Ordering::Relaxed);
            close(app, &target, Outcome::Cancelled)
        }
        Output::Failed(message) => problem(app, &target, guard, receiver, &message),
    }
}

fn submit(
    app: &AppHandle,
    text: &str,
    cancel: &Arc<AtomicBool>,
    sender: &Sender<SessionMsg>,
) -> bool {
    let reply_to = sender.clone();
    let job = Job {
        text: text.to_owned(),
        cancel: Arc::clone(cancel),
        reply: Box::new(move |event| reply_to.send(SessionMsg::Job(event)).is_ok()),
    };
    let submitted = app.state::<Engine>().submit(job);
    if !submitted {
        log::line("proofread not started: the model worker has stopped");
    }
    submitted
}

fn wait_for_output(app: &AppHandle, receiver: &Receiver<SessionMsg>) -> Output {
    loop {
        match receiver.recv() {
            Ok(SessionMsg::Job(JobEvent::Started)) => set_view(app, View::Processing),
            Ok(SessionMsg::Job(JobEvent::Finished(result))) => {
                return match result {
                    Ok(proofread) => Output::Done(proofread),
                    Err(JobError::Cancelled) => Output::Cancelled,
                    Err(JobError::Unavailable(message)) => Output::Failed(message),
                    Err(JobError::Failed(message)) => Output::Failed(message.to_owned()),
                };
            }
            Ok(SessionMsg::Cancel) | Err(_) => return Output::Cancelled,
            // The state machine does not let Apply / Record through before a result.
            Ok(SessionMsg::Apply | SessionMsg::Record(..)) => {}
        }
    }
}

pub(super) fn wait_for_decision(receiver: &Receiver<SessionMsg>) -> bool {
    matches!(decision(receiver), Decision::Apply)
}

fn decision(receiver: &Receiver<SessionMsg>) -> Decision {
    loop {
        match receiver.recv() {
            Ok(SessionMsg::Apply) => return Decision::Apply,
            Ok(SessionMsg::Record(gold, recording)) => return Decision::Record(gold, recording),
            Ok(SessionMsg::Cancel) | Err(_) => return Decision::Cancel,
            Ok(SessionMsg::Job(_)) => {}
        }
    }
}

/// Proofreading failed after the copy: restore the clipboard now, show the
/// reason, and close on Enter / Esc.
fn problem(
    app: &AppHandle,
    target: &Target,
    guard: RestoreGuard,
    receiver: &Receiver<SessionMsg>,
    message: &str,
) -> Outcome {
    let outcome = Outcome::Aborted("proofread failed");
    if controller(app).dispatch(Event::ProofreadFinished { changed: false }) != Effect::ShowResult {
        return close(app, target, Outcome::Cancelled);
    }
    drop(guard);
    set_view(
        app,
        View::Problem {
            message: message.to_owned(),
        },
    );
    decision(receiver);
    close(app, target, outcome)
}

/// A finished proofread, waiting for the user's decision.
struct Pending {
    target: Target,
    original: String,
    proofread: Proofread,
    count_after_copy: ChangeCount,
    guard: RestoreGuard,
}

fn log_prepared(prepared: &diffview::Prepared) {
    log::line(&format!(
        "diff rows={} changed={} notes={}",
        prepared.view.rows.len(),
        prepared.changed,
        prepared.view.notes.len()
    ));
}

/// Shows the diff (or 「修正なし」) and acts on Enter / Esc.
fn decide(
    app: &AppHandle,
    config: &Config,
    pending: Pending,
    receiver: &Receiver<SessionMsg>,
) -> Outcome {
    let Pending {
        target,
        original,
        proofread,
        count_after_copy,
        guard,
    } = pending;
    // One rule for "changed" (the diff's), for the state machine and the view.
    let prepared = diffview::prepare(&original, &proofread.text, &proofread.unproofread);
    let changed = prepared.changed;
    log_prepared(&prepared);
    if controller(app).dispatch(Event::ProofreadFinished { changed }) != Effect::ShowResult {
        // Esc won the race against the result.
        return close(app, &target, Outcome::Cancelled);
    }
    allow_record(app, &original, &proofread.text);
    let context = RecordContext {
        source: &original,
        proofread: &proofread,
    };
    if !changed {
        // Nothing will be pasted unless recorded: give the clipboard back now.
        drop(guard);
        let notes = prepared.view.notes;
        return unchanged(app, config, &target, &context, notes, receiver);
    }
    let copied = (count_after_copy, guard);
    show_result(
        app,
        config,
        &target,
        &context,
        prepared.view,
        copied,
        receiver,
    )
}

/// The diff: Enter pastes nogoji's output, 「手で修正する」 the user's text.
fn show_result(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    context: &RecordContext<'_>,
    diff: DiffView,
    copied: (ChangeCount, RestoreGuard),
    receiver: &Receiver<SessionMsg>,
) -> Outcome {
    let output = context.proofread.text.clone();
    set_view(app, View::Result { diff, output });
    match decision(receiver) {
        Decision::Apply => {
            let (count, guard) = copied;
            apply_and_report(app, config, target, &context.proofread.text, count, guard)
        }
        Decision::Record(gold, recording) => {
            record_and_paste(app, config, target, context, &gold, recording, Some(copied))
        }
        Decision::Cancel => close(app, target, Outcome::Cancelled),
    }
}

/// From now on a record request can be checked against the length limit.
fn allow_record(app: &AppHandle, source: &str, output: &str) {
    controller(app).lock().record_lengths = Some((char_count(source), char_count(output)));
}

/// 「修正なし」: Enter / Esc close; 「手で修正する」 pastes (and maybe records) the
/// user's text (with a fresh clipboard snapshot, the first one is restored).
fn unchanged(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    context: &RecordContext<'_>,
    notes: Vec<String>,
    receiver: &Receiver<SessionMsg>,
) -> Outcome {
    let output = context.proofread.text.clone();
    set_view(app, View::Unchanged { notes, output });
    match decision(receiver) {
        Decision::Record(gold, recording) => {
            record_and_paste(app, config, target, context, &gold, recording, None)
        }
        Decision::Apply | Decision::Cancel => close(app, target, Outcome::Unchanged),
    }
}

/// Enter: paste, and if the paste was dropped (or the OS refused the
/// target right before Cmd+V), say why. `guard` is dropped inside `apply`,
/// so the clipboard is settled before the notice is shown: back to the
/// user's, or holding the fixed text when the input field may be another
/// one. A whole-field selection may stay selected on purpose after a
/// refusal (no key (→) is sent to a target that may not be driven) and
/// when the field may be another one (the → would land there).
pub(super) fn apply_and_report(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    output: &str,
    count_after_copy: ChangeCount,
    guard: RestoreGuard,
) -> Outcome {
    let outcome = apply(app, config, target, output, count_after_copy, guard);
    match outcome {
        Outcome::PasteAborted(abort) => {
            if abort.may_deselect() {
                undo_select_all(app, target);
            }
            show_notice(app, abort);
        }
        Outcome::TargetRefused(refusal) => {
            undo_select_all(app, target);
            show_message(app, &paste_refused_message(refusal.message()));
        }
        _ => {}
    }
    outcome
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn decided(msg: SessionMsg) -> Decision {
        let (sender, receiver) = mpsc::channel();
        sender.send(msg).expect("send");
        decision(&receiver)
    }

    #[test]
    fn the_checkbox_state_reaches_the_decision() {
        let off = decided(SessionMsg::Record(
            "直した文".to_owned(),
            Recording::from(false),
        ));
        assert!(matches!(off, Decision::Record(gold, Recording::Off) if gold == "直した文"));
        let on = decided(SessionMsg::Record(
            "直した文".to_owned(),
            Recording::from(true),
        ));
        assert!(matches!(on, Decision::Record(_, Recording::On)));
    }
}
