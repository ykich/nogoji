//! First run: download the models and the dictionary, then start the model
//! worker without restarting the app.
//!
//! - The worker is not started while a planned file is missing (it would
//!   only fail and show the model dialog). Its `LoadSpec` waits here, and
//!   [`refresh`] starts it once the plan is empty: after a finished
//!   download, or when the files were put in place by hand meanwhile.
//! - While the spec waits ("the gate is open"), the tray menu has
//!   「モデルをダウンロード…」 and the hotkey opens the first-run window
//!   instead of proofreading. Once the worker starts the gate never opens
//!   again: the worker keeps its models in memory.
//! - Nothing downloads until the window's 「ダウンロードする」 calls
//!   [`start`]. The job's `JoinHandle` goes to a watcher thread (so the
//!   worker starts even with the window closed); its `JobControl` stays here
//!   for progress and cancel.
//!
//! Locks: every decision is made under the `Onboarding` lock (see `gate`),
//! which may take the session controller's lock (to read the quit state)
//! and the engine's status lock, in that order and never the other way
//! round. Tray and window calls wait for the main thread, so they are made
//! only after the lock is released.

pub mod commands;
mod gate;
mod targets;
pub mod window;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::download::error::{DownloadError, IoOp};
use crate::download::job::{self, JobHandle};
use crate::download::plan::{self, Plan, Target};
use crate::download::progress::{JobControl, Snapshot};
use crate::engine::{self, Engine, LoadSpec, WorkerStart};
use crate::log;
use crate::notices;
use crate::paths::AppPaths;
use crate::session;
use crate::tray;

pub use gate::stop_download_before_exit;
use gate::{Hotkey, Refresh, StartAction};
pub use targets::{at_startup, download_targets, replaced, AutoOpen, Startup, StartupFacts};

const WATCH_THREAD_NAME: &str = "nogoji-download-watch";
/// How long a quit waits for a cancelled download to stop (it stops
/// before its next chunk, and removes its `.part` file first).
const QUIT_WAIT: Duration = Duration::from_secs(3);
const QUIT_WAIT_STEP: Duration = Duration::from_millis(50);

/// Managed by Tauri for the whole run, from before the hotkey is registered.
pub struct Onboarding {
    inner: Mutex<Inner>,
}

struct Inner {
    targets: Vec<Target>,
    /// The worker's spec until it is started; `Some` = the gate is open.
    pending: Option<LoadSpec>,
    /// The last job's control (progress and cancel).
    job: Option<JobControl>,
}

impl Inner {
    /// What is missing now; empty (without looking) once the worker runs.
    fn missing(&self) -> Plan {
        if self.pending.is_some() {
            plan::plan(&self.targets)
        } else {
            Plan::default()
        }
    }

    fn job_snapshot(&self) -> Option<Snapshot> {
        self.job.as_ref().map(JobControl::snapshot)
    }
}

impl Onboarding {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn onboarding(app: &AppHandle) -> tauri::State<'_, Onboarding> {
    app.state::<Onboarding>()
}

/// Whether the worker still waits for files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// The worker waits; the plan of what is still missing.
    Open(Plan),
    /// The worker has been started.
    Closed,
}

/// Manages the state, before the hotkey is registered. Returns the spec
/// when the worker is to start now ([`finish_setup`] starts it).
pub fn manage(
    app: &AppHandle,
    targets: Vec<Target>,
    spec: LoadSpec,
    startup: Startup,
) -> Option<LoadSpec> {
    let (pending, start_now) = match startup {
        Startup::StartEngine => (None, Some(spec)),
        Startup::WaitForDownload { .. } => (Some(spec), None),
    };
    app.manage(Onboarding {
        inner: Mutex::new(Inner {
            targets,
            pending,
            job: None,
        }),
    });
    start_now
}

/// Called last in setup, after the tray exists (the worker reports its
/// status there): starts the worker, or marks it missing and opens the
/// window (unless dialogs are off or config.toml has a problem).
pub fn finish_setup(app: &AppHandle, startup: Startup, start_now: Option<LoadSpec>) {
    let Startup::WaitForDownload { open } = startup else {
        if let Some(spec) = start_now {
            engine::start(app, spec);
        }
        return;
    };
    let missing = onboarding(app).lock().missing();
    log::line(&format!(
        "onboarding: files missing assets={} bytes={}; the model worker waits for the download",
        missing.needed().len(),
        missing.download_bytes()
    ));
    app.state::<Engine>().mark_missing(app);
    match open {
        AutoOpen::Yes => window::open(app),
        AutoOpen::DialogsOff => notices::log_suppressed("first-run window"),
        AutoOpen::ConfigProblem => {
            log::line("onboarding: first-run window not opened (config problem)");
        }
    }
}

/// The single place that decides whether the worker may start: plans again
/// from what is on disk now and starts the worker when nothing is missing
/// (never once a quit is under way). Cheap (a few `lstat`s).
pub fn refresh(app: &AppHandle) -> Gate {
    let state = onboarding(app);
    let taken = {
        let mut inner = state.lock();
        let missing = inner.missing();
        let action = gate::refresh_action(
            inner.pending.is_some(),
            missing.is_empty(),
            session::quitting(app),
        );
        match action {
            Refresh::Closed => return Gate::Closed,
            Refresh::Open | Refresh::HoldForQuit => return Gate::Open(missing),
            Refresh::StartWorker => take_for_start(app, &mut inner),
        }
    };
    start_worker(app, taken);
    Gate::Closed
}

/// The worker's spec and its prepared channel, taken under the lock.
struct Taken {
    spec: Option<LoadSpec>,
    prepared: Option<WorkerStart>,
}

/// Under the lock: closes the gate, stores the worker's channel and shows
/// it as loading at once, so nobody sees "gate closed but files missing",
/// or "loading but no channel", in between.
fn take_for_start(app: &AppHandle, inner: &mut Inner) -> Taken {
    Taken {
        prepared: app.state::<Engine>().prepare_start(),
        spec: inner.pending.take(),
    }
}

/// After the lock: the tray and the worker thread.
fn start_worker(app: &AppHandle, taken: Taken) {
    tray::remove_download_item(app);
    if let Taken {
        spec: Some(spec),
        prepared: Some(prepared),
    } = taken
    {
        log::line("onboarding: files in place; starting the model worker");
        engine::spawn_worker(app, spec, prepared);
    }
}

/// The hotkey while files are missing: show the first-run window instead
/// of proofreading (no copy, no accessibility dialog). True when taken.
/// Safe before setup has managed the state (then it is not taken).
pub fn takes_hotkey(app: &AppHandle) -> bool {
    if app.try_state::<Onboarding>().is_none() {
        return false;
    }
    let gate_open = refresh(app) != Gate::Closed;
    match gate::hotkey_action(gate_open, notices::dialogs_off()) {
        Hotkey::Proofread => false,
        Hotkey::OpenWindow => {
            log::line("hotkey: files missing; showing the first-run window");
            window::open(app);
            true
        }
        Hotkey::Suppressed => {
            notices::log_suppressed("first-run window (hotkey)");
            true
        }
    }
}

/// A command refused for the state it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum StateError {
    /// 「中止」 with no download running.
    NotRunning,
}

/// What a command returns on failure: a download error or a refused state,
/// both `{"kind": …}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CommandError {
    Download(DownloadError),
    State(StateError),
}

/// 「ダウンロードする」 / 「もう一度」. Plans, checks and starts under one
/// lock, so files that finished in an earlier job are skipped and two
/// presses cannot start two jobs.
pub fn start(app: &AppHandle) -> Result<Snapshot, CommandError> {
    let state = onboarding(app);
    let mut inner = state.lock();
    let missing = inner.missing();
    let action = gate::start_action(
        inner.pending.is_some(),
        missing.is_empty(),
        gate::is_running(inner.job_snapshot()),
        session::quitting(app),
    );
    match action {
        StartAction::Done | StartAction::Ignore => Ok(view(&inner)),
        StartAction::AlreadyRunning => {
            log::line("onboarding: start refused kind=already-running");
            Err(CommandError::Download(DownloadError::AlreadyRunning))
        }
        StartAction::StartWorker => {
            let taken = take_for_start(app, &mut inner);
            let done = view(&inner);
            drop(inner);
            start_worker(app, taken);
            Ok(done)
        }
        StartAction::StartJob => start_job(app, &mut inner, missing),
    }
}

fn start_job(app: &AppHandle, inner: &mut Inner, missing: Plan) -> Result<Snapshot, CommandError> {
    let handle = job::start(missing).map_err(CommandError::Download)?;
    let control = handle.control.clone();
    let snapshot = handle.snapshot();
    if let Err(error) = watch(app, handle) {
        // Without the watcher the worker would never start: stop the job.
        control.cancel();
        return Err(CommandError::Download(error));
    }
    inner.job = Some(control);
    Ok(snapshot)
}

/// Waits for the job on a thread of its own, then lets [`refresh`] start
/// the worker if every file is in place.
fn watch(app: &AppHandle, handle: JobHandle) -> Result<(), DownloadError> {
    let app = app.clone();
    std::thread::Builder::new()
        .name(WATCH_THREAD_NAME.to_owned())
        .spawn(move || {
            // The job logs its own outcome.
            let _outcome = handle.join();
            refresh(&app);
        })
        .map(|_detached| ())
        .map_err(|_| DownloadError::Io {
            op: IoOp::StartThread,
        })
}

/// 「中止」. Refused when no download runs.
pub fn cancel(app: &AppHandle) -> Result<(), CommandError> {
    let state = onboarding(app);
    let inner = state.lock();
    match inner.job.as_ref() {
        Some(control) if gate::is_running(Some(control.snapshot())) => {
            log::line("onboarding: cancel requested");
            control.cancel();
            Ok(())
        }
        _ => Err(CommandError::State(StateError::NotRunning)),
    }
}

fn view(inner: &Inner) -> Snapshot {
    gate::download_view(inner.job_snapshot(), inner.pending.is_some())
}

/// The download's state for the window's poll.
pub fn snapshot(app: &AppHandle) -> Snapshot {
    let state = onboarding(app);
    let inner = state.lock();
    view(&inner)
}

/// True while a download job runs (a quit then cancels it first).
pub fn download_running(app: &AppHandle) -> bool {
    app.try_state::<Onboarding>()
        .is_some_and(|state| gate::is_running(state.lock().job_snapshot()))
}

/// On quit: cancels a running download and waits up to [`QUIT_WAIT`] for
/// it to stop (it removes its `.part` file before it does). The watcher's
/// [`refresh`] then sees the quit and leaves the worker unstarted.
pub fn stop_download_for_quit(app: &AppHandle) {
    let Some(state) = app.try_state::<Onboarding>() else {
        return;
    };
    let control = state.lock().job.clone();
    let Some(control) = control.filter(|control| gate::is_running(Some(control.snapshot()))) else {
        return;
    };
    control.cancel();
    log::line("download: cancelled at quit");
    let running = || gate::is_running(Some(control.snapshot()));
    if !gate::wait_until_stopped(running, QUIT_WAIT, QUIT_WAIT_STEP) {
        log::line(&format!(
            "download: still running after {} ms at quit; exiting anyway",
            QUIT_WAIT.as_millis()
        ));
    }
}

/// Where the files go, for the unsafe-destination message.
pub fn models_dir(paths: &AppPaths) -> String {
    paths.default_models_dir.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_serialize_with_a_kind_like_download_errors() {
        let json = |error: CommandError| serde_json::to_value(error).expect("json");
        assert_eq!(
            json(CommandError::State(StateError::NotRunning)),
            serde_json::json!({"kind": "not-running"})
        );
        assert_eq!(
            json(CommandError::Download(DownloadError::AlreadyRunning)),
            serde_json::json!({"kind": "already-running"})
        );
        assert_eq!(
            json(CommandError::Download(DownloadError::NotEnoughDisk {
                needed: 2,
                available: 1
            })),
            serde_json::json!({"kind": "not-enough-disk", "needed": 2, "available": 1})
        );
    }
}
