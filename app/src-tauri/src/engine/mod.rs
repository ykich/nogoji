//! The model worker: one dedicated thread that loads the `Proofreader`
//! once at startup and keeps it (it is `Send` but not `Sync`). Flows hand it
//! jobs over a channel; each job carries its own cancel flag and reply
//! callback, so a cancelled flow never sees a later result.
//!
//! Text content is never logged: only character counts, stage timings and
//! the number of unproofread lines.

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use nogoji_model::Proofreader;
use tauri::{AppHandle, Manager};

use crate::config::ModelSettings;
use crate::diffview::Unproofread;
use crate::engine_state::{self, EngineStatus};
use crate::log;
use crate::notices;
use crate::quit::WorkerActivity;
use crate::strength::Strength;
use crate::tray;
use crate::user_words::{self, UserWordsFile};

mod load;
mod model_folders;
#[cfg(test)]
mod model_probe;
mod serve;
#[cfg(test)]
mod test_dir;

pub use load::CpuOnly;
use load::{cpu_only, load_backend};
use serve::{serve, Served};

const WORKER_THREAD_NAME: &str = "nogoji-model";
const MESSAGE_FAILED: &str = "文章を修正する途中で失敗しました。";

/// A finished proofread. Not `Debug`: it holds the user's text.
pub struct Proofread {
    pub text: String,
    /// Stage 1's output (kept for feedback records).
    pub stage1: String,
    /// 修正の強さ the job ran with (kept for feedback records).
    pub strength: Strength,
    /// The romaji stage's output; `None` when it did not run.
    pub romaji: Option<String>,
    pub unproofread: Vec<Unproofread>,
}

pub enum JobError {
    Cancelled,
    /// The worker cannot proofread at all; the Japanese reason.
    Unavailable(String),
    /// This text could not be proofread; a Japanese line for the window.
    Failed(&'static str),
}

pub enum JobEvent {
    /// The worker took the job (it may have waited for the load).
    Started,
    Finished(Result<Proofread, JobError>),
}

/// Delivers an event to the flow; false when the flow has gone.
pub type Reply = Box<dyn Fn(JobEvent) -> bool + Send>;

pub struct Job {
    pub text: String,
    pub cancel: Arc<AtomicBool>,
    pub reply: Reply,
}

enum Command {
    Proofread(Job),
    Shutdown,
}

/// What the worker loads, and where to tell the user to look on failure.
pub struct LoadSpec {
    pub models: ModelSettings,
    /// 修正の強さ to load with (changed later without reloading).
    pub strength: Strength,
    pub config_file: PathBuf,
    /// The user dictionary (`<data dir>/words.txt`); checked before each job.
    pub user_words_file: PathBuf,
    pub demo: bool,
}

enum Backend {
    Model(Box<Proofreader>),
    Demo(Duration),
}

struct Inner {
    status: EngineStatus,
    busy: bool,
    /// Wanted 修正の強さ; the worker applies it before each job.
    strength: Strength,
    /// Wanted 「ひらがなで書くのがふつうの語を、ひらがなにする」; applied
    /// before each job like the strength.
    kana_style: bool,
    /// Whether the loaded models run on the CPU, and why.
    cpu_only: CpuOnly,
}

/// Shared handle to the worker; managed by Tauri.
pub struct Engine {
    inner: Mutex<Inner>,
    changed: Condvar,
    commands: Mutex<Option<Sender<Command>>>,
    /// Set by the first [`start`]; a second call is refused.
    started: AtomicBool,
    demo: bool,
}

impl Engine {
    pub fn new(demo: bool, strength: Strength, kana_style: bool) -> Self {
        Self {
            inner: Mutex::new(Inner {
                status: EngineStatus::Loading,
                busy: false,
                strength,
                kana_style,
                cpu_only: CpuOnly::No,
            }),
            changed: Condvar::new(),
            commands: Mutex::new(None),
            started: AtomicBool::new(false),
            demo,
        }
    }

    /// Plain values only, so a panic elsewhere leaves them usable.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes effect from the next job (a running one keeps its strength).
    pub fn set_strength(&self, strength: Strength) {
        self.lock().strength = strength;
        log::line(&format!("strength set to {}", strength.as_str()));
    }

    fn strength(&self) -> Strength {
        self.lock().strength
    }

    /// Takes effect from the next job (a running one keeps its setting).
    pub fn set_kana_style(&self, enabled: bool) {
        self.lock().kana_style = enabled;
        log::line(&format!("kana_style set to {enabled}"));
    }

    fn kana_style(&self) -> bool {
        self.lock().kana_style
    }

    pub fn is_demo(&self) -> bool {
        self.demo
    }

    pub fn status(&self) -> EngineStatus {
        self.lock().status.clone()
    }

    /// The models run on the CPU (no GPU found, or turned off in
    /// config.toml), so a correction takes seconds.
    pub fn cpu_only(&self) -> CpuOnly {
        self.lock().cpu_only
    }

    /// At startup, when the worker waits for the first-run download.
    pub fn mark_missing(&self, app: &AppHandle) {
        self.set_status(app, EngineStatus::Missing);
    }

    /// The first half of [`start`], safe under a caller's lock (no tray,
    /// no thread): claims the one start of this run, stores the channel's
    /// sender and shows the worker as loading. From here `submit` queues
    /// behind the load and `shutdown_and_wait` reaches the worker, so
    /// neither ever sees `Loading` without a sender. `None` when the worker
    /// was started already.
    pub fn prepare_start(&self) -> Option<WorkerStart> {
        if self.started.swap(true, Ordering::AcqRel) {
            log::line("engine: already started; not starting again");
            return None;
        }
        let (sender, receiver) = mpsc::channel();
        *self.commands.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        self.lock().status = EngineStatus::Loading;
        self.changed.notify_all();
        Some(WorkerStart { receiver })
    }

    pub fn activity(&self) -> Option<WorkerActivity> {
        let inner = self.lock();
        engine_state::worker_activity(&inner.status, inner.busy)
    }

    fn set_status(&self, app: &AppHandle, status: EngineStatus) {
        tray::set_status(app, engine_state::tray_label(&status, self.demo));
        self.lock().status = status;
        self.changed.notify_all();
    }

    fn set_busy(&self, busy: bool) {
        self.lock().busy = busy;
        self.changed.notify_all();
    }

    /// Queues a job. False when the worker is gone (after a quit).
    pub fn submit(&self, job: Job) -> bool {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|sender| sender.send(Command::Proofread(job)).is_ok())
    }

    /// Asks the worker to drop its models and end, then waits for it.
    /// Returns false on timeout.
    pub fn shutdown_and_wait(&self, limit: Duration) -> bool {
        let sender = self
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            // A send error means the worker already ended.
            let _worker_gone = sender.send(Command::Shutdown);
        }
        let inner = self.lock();
        let (_inner, waited) = self
            .changed
            .wait_timeout_while(inner, limit, |inner| inner.status != EngineStatus::Stopped)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.timed_out()
    }
}

fn engine(app: &AppHandle) -> tauri::State<'_, Engine> {
    app.state::<Engine>()
}

/// What [`Engine::prepare_start`] hands to [`spawn_worker`].
pub struct WorkerStart {
    receiver: Receiver<Command>,
}

/// Starts the worker thread. It loads, reports the result, then serves jobs.
/// Once per run: a second call would replace the channel and end the first
/// worker, so it is refused (and logged).
pub fn start(app: &AppHandle, spec: LoadSpec) {
    if let Some(prepared) = engine(app).prepare_start() {
        spawn_worker(app, spec, prepared);
    }
}

/// The second half of [`start`]: the thread (call it without holding locks;
/// the worker reports to the tray, which waits for the main thread).
pub fn spawn_worker(app: &AppHandle, spec: LoadSpec, prepared: WorkerStart) {
    let WorkerStart { receiver } = prepared;
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name(WORKER_THREAD_NAME.to_owned())
        .spawn(move || worker_main(&handle, &spec, &receiver));
    if let Err(error) = spawned {
        log::line(&format!("engine: worker not started: {error}"));
        let message = format!("{MESSAGE_FAILED}（作業用のスレッドを作れませんでした）");
        engine(app).set_status(app, EngineStatus::Failed { message });
    }
}

fn worker_main(app: &AppHandle, spec: &LoadSpec, receiver: &Receiver<Command>) {
    let state = engine(app);
    state.set_status(app, EngineStatus::Loading);
    let mut backend = load(app, &state, spec);
    let mut words = start_user_words(backend.as_mut(), &spec.user_words_file);
    while let Ok(Command::Proofread(job)) = receiver.recv() {
        refresh_user_words(backend.as_mut(), &mut words);
        if serve(&state, backend.as_mut(), job) == Served::Panicked {
            // The models may be in a broken state: drop them, never reuse
            // them, and tell the user to restart (no automatic reload).
            drop_models(backend.take());
            state.set_status(app, engine_state::after_panic(&state.status()));
        }
    }
    // Dropped here, on the thread that owns the models.
    drop_models(backend.take());
    log::line("engine: stopped");
    state.set_status(app, EngineStatus::Stopped);
}

/// Loads the backend and reports the outcome (dialog, tray, status).
fn load(app: &AppHandle, state: &Engine, spec: &LoadSpec) -> Option<Backend> {
    // Nothing loaded yet: no claim about the CPU until a load succeeds.
    state.lock().cpu_only = CpuOnly::No;
    match panic::catch_unwind(AssertUnwindSafe(|| load_backend(spec))) {
        Ok(Ok(backend)) => {
            // Asked outside the lock (it calls into llama.cpp), and stored
            // before Ready, so whoever sees Ready sees it too.
            let cpu = match &backend {
                Backend::Model(_) => cpu_only(spec.models.gpu_enabled),
                Backend::Demo(_) => CpuOnly::No,
            };
            state.lock().cpu_only = cpu;
            state.set_status(app, EngineStatus::Ready);
            Some(backend)
        }
        Ok(Err(message)) => {
            notices::model_problem(app, &message);
            state.set_status(app, EngineStatus::Failed { message });
            None
        }
        Err(_panic) => {
            log::line("engine: load panicked");
            state.set_status(app, engine_state::after_panic(&state.status()));
            None
        }
    }
}

/// Creates `words.txt` with its comment header when missing, then loads it.
/// Only for the models (the demo transform has no romaji stage).
fn start_user_words(backend: Option<&mut Backend>, path: &Path) -> UserWordsFile {
    let mut words = UserWordsFile::new(path.to_path_buf());
    if matches!(backend, Some(Backend::Model(_))) {
        match user_words::create_if_missing(path) {
            Ok(true) => log::line("user_words created"),
            Ok(false) => {}
            Err(kind) => log::line(&user_words::failure_line(kind)),
        }
    }
    refresh_user_words(backend, &mut words);
    words
}

/// Before each job: re-reads `words.txt` only if its stamp changed, or
/// while a recent stamp is not trusted yet (see `user_words`). A failure keeps the previous words. Counts only in the log.
/// Reading the file and building the model's tables run guarded inside
/// `refresh_with`: a panic there (none is known) keeps the previous words,
/// is logged once as `kind=panic` and is retried only when the file changes.
fn refresh_user_words(backend: Option<&mut Backend>, words: &mut UserWordsFile) {
    let Some(Backend::Model(proofreader)) = backend else {
        return;
    };
    let refresh = words.refresh_with(|words| proofreader.set_user_words(words));
    if let Some(line) = user_words::log_line(&refresh) {
        log::line(&line);
    }
}

/// Dropping models that panicked could panic again; that must not end the
/// worker (later jobs still need their "restart nogoji" answer).
fn drop_models(backend: Option<Backend>) {
    if panic::catch_unwind(AssertUnwindSafe(|| drop(backend))).is_err() {
        log::line("engine: dropping the models panicked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like the strength: the settings window changes the wanted value, and
    /// the worker reads it before each job (no reload).
    #[test]
    fn the_wanted_kana_style_is_what_the_next_job_reads() {
        let engine = Engine::new(true, Strength::Strong, true);
        assert!(engine.kana_style());
        engine.set_kana_style(false);
        assert!(!engine.kana_style());
        assert_eq!(engine.strength(), Strength::Strong);
        engine.set_kana_style(true);
        assert!(engine.kana_style());
    }
}
