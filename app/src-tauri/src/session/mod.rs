//! One proofread flow from hotkey to paste, and the shared state the UI
//! talks to.
//!
//! Each hotkey press that is accepted starts one background thread (the
//! "session"). It owns the clipboard guard and does all waiting. The UI
//! (Enter / Esc) and the model worker (`engine`) talk to it over one
//! channel, so cancelling while 「修正しています…」 is shown is just another
//! message. Every request first passes the state machine in `state`.

mod exit;
mod record;
mod review;

pub use exit::on_exit_requested;
pub use record::feedback_path;

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::app_state::AppState;
use crate::config::Config;
use crate::diffview::DiffView;
use crate::engine::{Engine, JobEvent};
use crate::engine_state::{plan_job, JobPlan};
use crate::feedback;
use crate::log;
use crate::notices;
use crate::onboarding;
use crate::platform::os::{self, Target};
use crate::platform::ChangeCount;
use crate::quit::{self, QuitState};
use crate::select_all;
use crate::state::{transition, Effect, Event, Phase};
use crate::textio::capture;
use crate::textio::guard::RestoreGuard;
use crate::textio::whole_field;
use crate::textio::{millis, paste, Outcome, PasteAbort, SNAPSHOT_INCOMPLETE_MESSAGE};
use crate::transform::char_count;
use crate::ui_windows::{self, PROOFREAD_LABEL};

/// Mirrors `EVENT.proofreadView` in ipc.ts.
const EVENT_VIEW: &str = "proofread:view";
const SESSION_THREAD_NAME: &str = "nogoji-session";
const QUIT_THREAD_NAME: &str = "nogoji-quit";
/// How long the "paste aborted" notice stays up.
const NOTICE_DURATION: Duration = Duration::from_millis(2_500);
/// How long a notice that also says where the fixed text is stays up: it is
/// read before the user pastes it by hand. The longest notice.
const LONG_NOTICE_DURATION: Duration = Duration::from_millis(4_000);
const MESSAGE_NOT_RECORDABLE: &str =
    "今は置き換えられません（結果を表示しているときだけ置き換えられます）。";

/// What the proofread window shows. Mirrors `ProofreadView` in ipc.ts.
/// Deliberately not `Debug`: it holds the user's text.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum View {
    Idle,
    /// The models are still loading (「準備しています…」).
    Preparing,
    Processing,
    /// 「修正なし」, with notes such as lines that were not proofread.
    /// `output` prefills the 「手で修正する」 editor.
    Unchanged {
        notes: Vec<String>,
        output: String,
    },
    Result {
        diff: DiffView,
        output: String,
    },
    /// Why a confirmed paste did not happen; closes by itself. No text content.
    Notice {
        message: String,
    },
    /// Why nothing could be proofread; closes on Enter / Esc. No text content.
    Problem {
        message: String,
    },
}

/// Messages to the session thread. Not `Debug`: a job result holds text.
enum SessionMsg {
    Job(JobEvent),
    Apply,
    /// 「手で修正する」 with the user's corrected text.
    Record(String, Recording),
    Cancel,
}

/// Whether a 「手で修正する」 correction goes into feedback.jsonl: the editor's
/// 「この修正を記録する」 checkbox as it was at ⌘Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recording {
    On,
    Off,
}

impl From<bool> for Recording {
    fn from(on: bool) -> Self {
        if on {
            Self::On
        } else {
            Self::Off
        }
    }
}

pub struct Controller {
    inner: Mutex<Inner>,
    /// Notified when a session ends, for a quit that waits for it.
    session_ended: Condvar,
}

struct Inner {
    phase: Phase,
    /// Channel to the running session, if any.
    sender: Option<Sender<SessionMsg>>,
    view: View,
    quit: QuitState,
    /// (source, output) lengths in characters while a result is shown, so a
    /// record request can be checked against the limit before it is sent.
    record_lengths: Option<(usize, usize)>,
    /// nogoji selected the whole field for this flow (select-all option).
    selected_all: bool,
    /// The input field in focus at the copy, checked again before Cmd+V;
    /// `None` when it could not be read (then the paste goes ahead as before).
    field_at_copy: Option<os::FocusedField>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                phase: Phase::Idle,
                sender: None,
                view: View::Idle,
                quit: QuitState::Running,
                record_lengths: None,
                selected_all: false,
                field_at_copy: None,
            }),
            session_ended: Condvar::new(),
        }
    }
}

impl Controller {
    /// The data stays consistent even if a holder panicked: every update is
    /// a single assignment.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn view(&self) -> View {
        self.lock().view.clone()
    }

    /// Feeds one event to the state machine and returns what to do.
    fn dispatch(&self, event: Event) -> Effect {
        let mut inner = self.lock();
        let (next, effect) = transition(inner.phase, event);
        if next != inner.phase {
            log::line(&format!("phase {:?} -> {next:?}", inner.phase));
        }
        inner.phase = next;
        effect
    }

    /// Waits until no session runs. Returns false on timeout.
    fn wait_until_idle(&self, timeout: Duration) -> bool {
        let inner = self.lock();
        let (_inner, waited) = self
            .session_ended
            .wait_timeout_while(inner, timeout, |inner| inner.phase != Phase::Idle)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.timed_out()
    }

    fn set_quit(&self, quit: QuitState) {
        self.lock().quit = quit;
    }

    fn send(&self, message: SessionMsg) {
        let delivered = self
            .lock()
            .sender
            .as_ref()
            .is_some_and(|sender| sender.send(message).is_ok());
        if !delivered {
            log::line("request dropped: no session is running");
        }
    }
}

fn controller(app: &AppHandle) -> tauri::State<'_, Controller> {
    app.state::<Controller>()
}

fn set_view(app: &AppHandle, view: View) {
    controller(app).lock().view = view.clone();
    if let Err(error) = app.emit_to(PROOFREAD_LABEL, EVENT_VIEW, view) {
        log::line(&format!("view update failed: {error}"));
    }
}

/// True once a quit has been requested (the hotkey is refused from then on).
pub fn quitting(app: &AppHandle) -> bool {
    !quit::hotkey_allowed(controller(app).lock().quit)
}

/// Called by the global-shortcut handler. Returns immediately.
pub fn on_hotkey(app: &AppHandle) {
    let state = controller(app);
    if !quit::hotkey_allowed(state.lock().quit) {
        log::line("hotkey ignored: quitting");
        return;
    }
    // Before the state machine: no flow starts, so nothing is copied and
    // the accessibility dialog does not appear on top of the window.
    if onboarding::takes_hotkey(app) {
        return;
    }
    match state.dispatch(Event::HotkeyPressed) {
        Effect::StartCapture => start_session(app),
        Effect::FocusWindow => ui_windows::focus_proofread(app),
        _ => log::line("hotkey ignored: a flow is already running"),
    }
}

/// Enter in the proofread window.
pub fn request_apply(app: &AppHandle) {
    let state = controller(app);
    match state.dispatch(Event::ApplyRequested) {
        Effect::Apply => state.send(SessionMsg::Apply),
        Effect::Cancel => state.send(SessionMsg::Cancel),
        _ => {}
    }
}

/// Esc (or the close button) in the proofread window.
pub fn request_cancel(app: &AppHandle) {
    let state = controller(app);
    if state.dispatch(Event::CancelRequested) == Effect::Cancel {
        state.send(SessionMsg::Cancel);
    }
}

fn start_session(app: &AppHandle) {
    let (sender, receiver) = mpsc::channel();
    controller(app).lock().sender = Some(sender.clone());
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name(SESSION_THREAD_NAME.to_owned())
        .spawn(move || run_session(&handle, &receiver, &sender));
    if let Err(error) = spawned {
        log::line(&format!("flow not started: {error}"));
        end_session(app);
    }
}

/// 「手で修正する」 (⌘Enter in the editor). Checks the length limit first, so
/// the window can say why instead of closing; then hands the text over.
/// The same checks apply with recording off.
pub fn request_record(app: &AppHandle, gold: String, recording: Recording) -> Result<(), String> {
    let state = controller(app);
    let Some((source_chars, output_chars)) = state.lock().record_lengths else {
        return Err(MESSAGE_NOT_RECORDABLE.to_owned());
    };
    feedback::check_gold(&gold).map_err(|error| error.to_string())?;
    feedback::check_lengths(source_chars, output_chars, char_count(&gold))
        .map_err(|error| error.to_string())?;
    match state.dispatch(Event::RecordRequested) {
        Effect::Record => {
            state.send(SessionMsg::Record(gold, recording));
            Ok(())
        }
        _ => Err(MESSAGE_NOT_RECORDABLE.to_owned()),
    }
}

fn end_session(app: &AppHandle) {
    let state = controller(app);
    {
        let mut inner = state.lock();
        inner.sender = None;
        inner.record_lengths = None;
        inner.selected_all = false;
        inner.field_at_copy = None;
    }
    state.dispatch(Event::SessionEnded);
    state.session_ended.notify_all();
}

/// Ends the session when dropped, so a panic in the flow still returns the
/// state machine to `Idle` (the clipboard guard, dropped first while
/// unwinding, has already restored the clipboard).
struct SessionEnd<'a> {
    app: &'a AppHandle,
}

impl Drop for SessionEnd<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            log::line("flow panicked; closing the window");
            ui_windows::hide_proofread(self.app);
            set_view(self.app, View::Idle);
        }
        end_session(self.app);
    }
}

/// Body of the session thread. Logs every step; never logs text content.
fn run_session(app: &AppHandle, receiver: &Receiver<SessionMsg>, sender: &Sender<SessionMsg>) {
    let _end = SessionEnd { app };
    let started = Instant::now();
    let outcome = session_steps(app, receiver, sender);
    log::line(&format!(
        "outcome={outcome:?} total_ms={}",
        millis(started.elapsed())
    ));
}

fn session_steps(
    app: &AppHandle,
    receiver: &Receiver<SessionMsg>,
    sender: &Sender<SessionMsg>,
) -> Outcome {
    let config = app.state::<AppState>().config();
    // Without models there is nothing to do with a copy: do not send Cmd+C.
    if let JobPlan::Unavailable(message) = plan_job(&app.state::<Engine>().status()) {
        return unavailable(app, receiver, &message);
    }
    if !os::input_permitted() {
        notices::accessibility_missing(app);
        controller(app).dispatch(Event::CaptureFailed);
        return Outcome::Aborted("accessibility permission missing");
    }
    let captured = match capture::capture(app, &config) {
        Ok(captured) => captured,
        Err(outcome) => {
            controller(app).dispatch(Event::CaptureFailed);
            match outcome {
                // The user asked for the whole field: say why it was not taken.
                Outcome::WholeFieldRefused(refusal) => show_message(app, &refusal.message()),
                Outcome::TargetRefused(refusal) => show_message(app, refusal.message()),
                Outcome::SnapshotIncomplete => show_message(app, SNAPSHOT_INCOMPLETE_MESSAGE),
                _ => {}
            }
            return outcome;
        }
    };
    if controller(app).dispatch(Event::CaptureSucceeded) != Effect::ShowProgress {
        // Cancelled (by a quit) while Cmd+C was in flight. Dropping
        // `captured` here restores the clipboard; no window is shown.
        if captured.selected_all {
            whole_field::deselect(app, &captured.target);
        }
        drop(captured);
        return Outcome::Cancelled;
    }
    set_view(app, review::waiting_view(app));
    ui_windows::show_proofread(app);
    review::review(app, &config, captured, receiver, sender)
}

/// The models failed to load: show the reason (no copy was made) and close
/// on Enter / Esc, handing focus back to the app in front.
fn unavailable(app: &AppHandle, receiver: &Receiver<SessionMsg>, message: &str) -> Outcome {
    let outcome = Outcome::Aborted("models unavailable");
    let target = match capture::frontmost_target(app) {
        Ok(target) => target,
        Err(_) => {
            controller(app).dispatch(Event::CaptureFailed);
            return outcome;
        }
    };
    if controller(app).dispatch(Event::EngineUnavailable) != Effect::ShowResult {
        return Outcome::Cancelled;
    }
    set_view(
        app,
        View::Problem {
            message: message.to_owned(),
        },
    );
    ui_windows::show_proofread(app);
    review::wait_for_decision(receiver);
    close(app, &target, outcome)
}

/// Hides the window, clears the text from it and returns focus to the app
/// the text came from.
fn leave_window(app: &AppHandle, target: &Target) -> bool {
    ui_windows::hide_proofread(app);
    set_view(app, View::Idle);
    match os::return_focus(app, target) {
        Ok(refocus) => {
            log::line(&format!(
                "refocus ms={} activate_accepted={}",
                millis(refocus.waited),
                refocus.activate_accepted
            ));
            true
        }
        Err(error) => {
            log::line(&format!("refocus failed: {error}"));
            false
        }
    }
}

/// Tells the user why Enter did not paste: a line in the window, which
/// closes by itself. Shown without taking focus from the app in front.
fn show_notice(app: &AppHandle, abort: PasteAbort) {
    show_message_for(app, abort.message(), notice_duration(abort));
}

/// How long the notice for `abort` stays up: longer when it also says that
/// the fixed text is on the clipboard.
fn notice_duration(abort: PasteAbort) -> Duration {
    if abort.keeps_clipboard() {
        LONG_NOTICE_DURATION
    } else {
        NOTICE_DURATION
    }
}

/// A short line in the window that closes by itself, shown without taking
/// focus from the app in front. Never text content.
fn show_message(app: &AppHandle, message: &str) {
    show_message_for(app, message, NOTICE_DURATION);
}

/// [`show_message`], up for `duration`.
fn show_message_for(app: &AppHandle, message: &str, duration: Duration) {
    set_view(
        app,
        View::Notice {
            message: message.to_owned(),
        },
    );
    ui_windows::show_notice(app);
    sleep(duration);
    ui_windows::hide_notice(app);
    set_view(app, View::Idle);
}

/// Ends a flow without pasting.
fn close(app: &AppHandle, target: &Target, outcome: Outcome) -> Outcome {
    leave_window(app, target);
    undo_select_all(app, target);
    outcome
}

/// Nothing was pasted over a whole-field selection nogoji made: undo it
/// (→), so the next keystroke cannot replace the whole text. Once per flow.
/// Like the paste, waits `paste_delay` first: the app is frontmost again,
/// but its text field may not have the keyboard yet, and a → sent too
/// early would be lost.
fn undo_select_all(app: &AppHandle, target: &Target) {
    let selected_all = std::mem::take(&mut controller(app).lock().selected_all);
    if select_all::needs_deselect(selected_all, false) {
        sleep(app.state::<AppState>().config().paste_delay);
        whole_field::deselect(app, target);
    }
}

/// Enter: back to the original app, paste, and (when `guard` drops at the
/// end) restore the clipboard, unless the paste stopped because the input
/// field may be another one (then the fixed text stays on the clipboard).
fn apply(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    output: &str,
    count_after_copy: ChangeCount,
    mut guard: RestoreGuard,
) -> Outcome {
    if !leave_window(app, target) {
        return Outcome::PasteAborted(PasteAbort::FocusNotReturned);
    }
    match guard.clipboard().change_count() {
        Ok(count) if count == count_after_copy => {}
        // The user copied something while the window was open: their newer
        // clipboard wins, so nothing is pasted and nothing is restored.
        Ok(_) => return Outcome::PasteAborted(PasteAbort::ClipboardChanged),
        Err(error) => {
            log::line(&format!("paste skipped: {error}"));
            return Outcome::PasteAborted(PasteAbort::clipboard_failed(error.is_busy()));
        }
    }
    // The Enter key that confirmed may still be down.
    if let Err(error) = os::wait_keys_released(os::KEY_RELEASE_TIMEOUT) {
        log::line(&format!("paste skipped: {error}"));
        return Outcome::PasteAborted(PasteAbort::KeysHeld);
    }
    // Frontmost app != focused input field; give the field time to refocus.
    sleep(config.paste_delay);
    let field_at_copy = controller(app).lock().field_at_copy.take();
    paste::paste(
        app,
        config,
        target,
        output,
        field_at_copy.as_ref(),
        &mut guard,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_that_says_where_the_text_is_stays_up_longer() {
        for abort in PasteAbort::ALL {
            let expected = if abort.keeps_clipboard() {
                LONG_NOTICE_DURATION
            } else {
                NOTICE_DURATION
            };
            assert_eq!(notice_duration(abort), expected, "{abort:?}");
        }
        assert_eq!(
            notice_duration(PasteAbort::FieldChanged),
            Duration::from_millis(4_000)
        );
        // The quit waits for the longest notice.
        assert!(LONG_NOTICE_DURATION >= NOTICE_DURATION);
    }
}
