//! Quitting while a flow or the model worker is running.

use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::{controller, request_cancel, LONG_NOTICE_DURATION, QUIT_THREAD_NAME};
use crate::app_state::AppState;
use crate::engine::Engine;
use crate::log;
use crate::onboarding;
use crate::platform::os;
use crate::quit::{self, ExitDecision, FlowLimits, QuitState};
use crate::textio::{capture, field, millis};

/// Called for every exit request with a code (menu 「終了」, Cmd+Q).
/// Returns true when the exit must be prevented for now: a running flow is
/// cancelled first (so the clipboard guard restores), the model worker is
/// stopped (so it drops its models on its own thread), and a waiter thread
/// exits afterwards.
pub fn on_exit_requested(app: &AppHandle, code: i32) -> bool {
    // Read before the controller's lock: onboarding takes its own lock
    // first and the controller's second, never the other way round.
    let download_running = onboarding::download_running(app);
    let state = controller(app);
    // A running download counts like a busy worker: it is cancelled (and
    // its `.part` removed) before the exit.
    let worker_running = app.state::<Engine>().activity().is_some() || download_running;
    let (first_request, decision) = {
        let mut inner = state.lock();
        let (next, decision) = quit::on_exit_request(inner.quit, inner.phase, worker_running);
        let first_request = inner.quit == QuitState::Running;
        inner.quit = next;
        (first_request, decision)
    };
    match decision {
        ExitDecision::Allow => stop_late_download(app, code, first_request),
        ExitDecision::KeepWaiting => true,
        ExitDecision::CancelAndWait => {
            log::line("quit: waiting for the flow and the model worker to end");
            request_cancel(app);
            match spawn_quit_waiter(app, code) {
                Ok(()) => true,
                Err(error) => {
                    log::line(&format!("quit: waiter not started ({error}); exiting now"));
                    state.set_quit(QuitState::Approved);
                    false
                }
            }
        }
    }
}

/// A start that slipped in between the first check and the decision: the
/// quit is approved now (so no further start is accepted), and this one
/// is stopped like on the busy path before the exit. True: exit prevented
/// for now; the waiter exits.
fn stop_late_download(app: &AppHandle, code: i32, first_request: bool) -> bool {
    let running = onboarding::download_running(app);
    if !onboarding::stop_download_before_exit(first_request, true, running) {
        return false;
    }
    log::line("quit: a download started meanwhile; stopping it first");
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name(QUIT_THREAD_NAME.to_owned())
        .spawn(move || {
            onboarding::stop_download_for_quit(&handle);
            handle.exit(code);
        });
    match spawned {
        Ok(_detached) => true,
        Err(error) => {
            log::line(&format!("quit: waiter not started ({error}); exiting now"));
            false
        }
    }
}

/// Long enough for a flow to finish capture or paste with the current
/// settings; cancel does not interrupt those steps.
fn flow_wait_limit(app: &AppHandle) -> Duration {
    let config = app.state::<AppState>().config();
    quit::wait_limit(&FlowLimits {
        key_release: os::KEY_RELEASE_TIMEOUT,
        copy_wait: capture::copy_wait_limit(config.copy_timeout),
        refocus: os::REFOCUS_TIMEOUT,
        paste_delay: config.paste_delay,
        restore_delay: config.restore_delay,
        field_check: field::FIELD_CHECK_LIMIT,
        notice: LONG_NOTICE_DURATION,
    })
}

fn spawn_quit_waiter(app: &AppHandle, code: i32) -> std::io::Result<()> {
    let handle = app.clone();
    thread::Builder::new()
        .name(QUIT_THREAD_NAME.to_owned())
        .spawn(move || {
            wait_for_flow(&handle);
            onboarding::stop_download_for_quit(&handle);
            stop_worker(&handle);
            controller(&handle).set_quit(QuitState::Approved);
            handle.exit(code);
        })
        .map(|_detached| ())
}

fn wait_for_flow(app: &AppHandle) {
    let limit = flow_wait_limit(app);
    let started = Instant::now();
    if controller(app).wait_until_idle(limit) {
        log::line(&format!(
            "quit: flow ended after {} ms",
            millis(started.elapsed())
        ));
    } else {
        log::line(&format!(
            "quit: flow still running after {} ms; exiting anyway (clipboard may not be restored)",
            millis(limit)
        ));
    }
}

/// The flow's cancel flag already reached a running job; this stops the
/// worker after it, or after an ongoing load (which cannot be interrupted).
fn stop_worker(app: &AppHandle) {
    let engine = app.state::<Engine>();
    let Some(activity) = engine.activity() else {
        return;
    };
    let limit = quit::worker_wait_limit(activity);
    let started = Instant::now();
    if engine.shutdown_and_wait(limit) {
        log::line(&format!(
            "quit: model worker stopped after {} ms ({activity:?})",
            millis(started.elapsed())
        ));
    } else {
        log::line(&format!(
            "quit: model worker still {activity:?} after {} ms; exiting anyway",
            millis(limit)
        ));
    }
}
