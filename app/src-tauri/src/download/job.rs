//! One download job: check the destinations and the free space, then fetch
//! the planned files one after another.
//!
//! - A file that finished stays in place when a later one fails or the job
//!   is cancelled; the next job's plan sees it as present and skips it.
//! - One job at a time per process: [`spawn`] takes a static guard and the
//!   job thread gives it back when it ends, panic or not. No lock between
//!   processes is needed: tauri-plugin-single-instance keeps nogoji to one
//!   process.
//! - Every job gets a fresh [`JobControl`], so a cancel never carries over.

use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use super::archive;
use super::assets::{AssetId, ZipEntry};
use super::clock::{Clock, MonotonicClock};
use super::error::{DownloadError, IoOp, UnsafeReason};
use super::fetch::{self, Expected, Streaming};
use super::http::HttpTransport;
use super::plan::{Item, Plan};
use super::progress::{JobControl, JobState, Snapshot, Stage};
use super::transport::Transport;
use crate::fsutil;
use crate::log;
use crate::platform::os::fs as os_fs;
use crate::platform::ChainCheck;

const THREAD_NAME: &str = "nogoji-download";

/// Set while a job thread runs.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Free bytes on the volume holding a folder (the app uses
/// [`os_fs::free_space`]).
pub type FreeSpace<'a> = dyn Fn(&Path) -> std::io::Result<u64> + Send + 'a;

/// What a job runs with, borrowed.
pub struct JobEnv<'a> {
    pub transport: &'a dyn Transport,
    pub free_space: &'a FreeSpace<'a>,
    /// For the throughput watchdog.
    pub clock: &'a dyn Clock,
    pub control: &'a JobControl,
}

/// What a job thread owns: the network, the free-space probe and the clock.
pub struct Services {
    pub transport: Box<dyn Transport>,
    pub free_space: Box<FreeSpace<'static>>,
    pub clock: Box<dyn Clock>,
}

impl Services {
    /// The real ones: HTTPS, statfs and the monotonic clock.
    pub fn real() -> Self {
        Self {
            transport: Box::new(HttpTransport::new()),
            free_space: Box::new(os_fs::free_space),
            clock: Box::new(MonotonicClock::new()),
        }
    }
}

/// A running (or finished) job. Poll `control.snapshot()`; it ends in Done,
/// Failed or Cancelled.
pub struct JobHandle {
    pub control: JobControl,
    pub join: JoinHandle<Result<(), DownloadError>>,
}

impl JobHandle {
    pub fn snapshot(&self) -> Snapshot {
        self.control.snapshot()
    }

    /// Tests only: the app cancels through a clone of `control`, since the
    /// handle itself goes to the thread that joins it.
    #[cfg(test)]
    pub fn cancel(&self) {
        self.control.cancel();
    }

    #[cfg(test)]
    pub fn is_finished(&self) -> bool {
        self.join.is_finished()
    }

    /// Waits for the thread. A panic is reported as [`DownloadError::Internal`].
    pub fn join(self) -> Result<(), DownloadError> {
        self.join.join().unwrap_or(Err(DownloadError::Internal))
    }
}

/// Starts `plan` on a new thread with the real services.
pub fn start(plan: Plan) -> Result<JobHandle, DownloadError> {
    spawn(plan, Services::real())
}

/// Starts `plan` on a new thread. Refused with
/// [`DownloadError::AlreadyRunning`] while another job runs. The snapshot is
/// already `Running` when this returns.
pub fn spawn(plan: Plan, services: Services) -> Result<JobHandle, DownloadError> {
    spawn_with_control(plan, services, JobControl::new())
}

/// [`spawn`] with a given control (tests attach an observer to it first).
pub(super) fn spawn_with_control(
    plan: Plan,
    services: Services,
    control: JobControl,
) -> Result<JobHandle, DownloadError> {
    let guard = RunningGuard::take()?;
    mark_running(&control, &plan);
    let job_control = control.clone();
    let join = std::thread::Builder::new()
        .name(THREAD_NAME.to_owned())
        .spawn(move || {
            let result = work_catching_panics(&plan, &services, &job_control);
            // Free the slot before the final snapshot is visible, so a start
            // issued by whoever sees Done/Failed/Cancelled is accepted.
            drop(guard);
            publish(&job_control, result);
            result
        })
        .map_err(|_| {
            // The closure (and with it the guard) is dropped: the slot is
            // free. Nobody holds the control, so only the log hears of it.
            let error = DownloadError::Io {
                op: IoOp::StartThread,
            };
            log::line(&format!("download: stopped kind={}", error.as_str()));
            error
        })?;
    Ok(JobHandle { control, join })
}

/// Holds [`RUNNING`]; dropping it (also while unwinding) frees the slot.
struct RunningGuard;

impl RunningGuard {
    fn take() -> Result<Self, DownloadError> {
        RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| DownloadError::AlreadyRunning)
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

/// [`work`] on the job thread. After a panic (the hook has logged where) the
/// `.part` files and zips the job may have left are removed, and the outcome
/// is [`DownloadError::Internal`].
fn work_catching_panics(
    plan: &Plan,
    services: &Services,
    control: &JobControl,
) -> Result<(), DownloadError> {
    let env = JobEnv {
        transport: services.transport.as_ref(),
        free_space: services.free_space.as_ref(),
        clock: services.clock.as_ref(),
        control,
    };
    catch_unwind(AssertUnwindSafe(|| work(plan, &env))).unwrap_or_else(|_| {
        clean_up_after_panic(plan);
        Err(DownloadError::Internal)
    })
}

/// Runs `plan` to the end on this thread and publishes the outcome in the
/// control's snapshot. Not guarded: [`spawn`] is the entry point; this is
/// for the tests.
#[cfg(test)]
pub(super) fn run(plan: &Plan, env: &JobEnv<'_>) -> Result<(), DownloadError> {
    mark_running(env.control, plan);
    let result = work(plan, env);
    publish(env.control, result);
    result
}

/// All of a job's file work; does not publish the outcome.
fn work(plan: &Plan, env: &JobEnv<'_>) -> Result<(), DownloadError> {
    log::line(&format!(
        "download: start assets={} bytes={}",
        plan.needed().len(),
        plan.download_bytes()
    ));
    // Cancelled already: no folder is made and nothing is removed.
    if env.control.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    prepare(plan, env)?;
    fetch_all(plan, env)
}

fn mark_running(control: &JobControl, plan: &Plan) {
    control.update(|snapshot| {
        *snapshot = Snapshot {
            state: JobState::Running,
            overall_total: plan.work_bytes(),
            ..Snapshot::default()
        };
    });
}

/// Makes the outcome visible and logs it. Cancelled is a state of its own
/// with no error; any other error is Failed.
fn publish(control: &JobControl, result: Result<(), DownloadError>) {
    control.update(|snapshot| {
        (snapshot.state, snapshot.error) = match result {
            Ok(()) => (JobState::Done, None),
            Err(DownloadError::Cancelled) => (JobState::Cancelled, None),
            Err(error) => (JobState::Failed, Some(error)),
        };
    });
    match result {
        Ok(()) => log::line("download: done"),
        Err(error) => log::line(&format!(
            "download: stopped asset={} kind={}",
            control.snapshot().asset.map_or("none", AssetId::as_str),
            error.as_str()
        )),
    }
}

/// Removes what an interrupted job may have left: `.part` files and zips.
fn remove_leftovers(plan: &Plan) -> Result<(), DownloadError> {
    for item in plan.all() {
        for leftover in leftovers(item) {
            fetch::remove_if_present(&leftover)?;
        }
    }
    Ok(())
}

/// [`remove_leftovers`], but going on past a failure (each is logged).
fn clean_up_after_panic(plan: &Plan) {
    for item in plan.all() {
        for leftover in leftovers(item) {
            if let Err(error) = fetch::remove_if_present(&leftover) {
                log::line(&format!(
                    "download: could not clean up after a panic kind={}",
                    error.as_str()
                ));
            }
        }
    }
}

/// Before anything is downloaded: destinations, folders, leftovers, space.
fn prepare(plan: &Plan, env: &JobEnv<'_>) -> Result<(), DownloadError> {
    // A destination that may not be replaced stops the job while nothing has
    // been downloaded.
    for item in plan.needed() {
        fetch::check_destination(&item.dest)?;
    }
    let folders = folders(plan.needed())?;
    // Before anything is created or narrowed: a folder not made yet is
    // judged by the nearest one that exists.
    for folder in &folders {
        check_chain(folder)?;
    }
    for folder in &folders {
        // Creates it 0700, or tightens nogoji's existing folder to 0700; a
        // symlinked folder is left as it is.
        fsutil::ensure_private_dir(folder).map_err(DownloadError::io(IoOp::CreateDir))?;
        check_folder(folder)?;
    }
    remove_leftovers(plan)?;
    // After the cleanup, so space held by stale files counts as free.
    let needed = plan.peak_disk_bytes();
    for folder in &folders {
        let available = (env.free_space)(folder).map_err(DownloadError::io(IoOp::FreeSpace))?;
        if available < needed {
            return Err(DownloadError::NotEnoughDisk { needed, available });
        }
    }
    Ok(())
}

/// The folder (a symlinked one resolved) must be the user's own and not
/// writable by group or others: someone else could otherwise swap files in
/// it between the checks and the rename.
fn check_folder(folder: &Path) -> Result<(), DownloadError> {
    let unsafe_folder = DownloadError::UnsafeDestination {
        reason: UnsafeReason::Folder,
    };
    // One look at the folder, in the OS module. A failed look is an I/O
    // error, or `UnsupportedFileSystem` if the OS says the volume cannot
    // answer (Windows reads only security info here, so in practice that
    // comes from the `.part` check in `fetch`).
    let private = os_fs::folder_is_private(folder).map_err(DownloadError::of_look(IoOp::Stat))?;
    if !private {
        return Err(unsafe_folder);
    }
    Ok(())
}

/// Nobody else may rename or replace the folder or one above it (Q133):
/// they could otherwise move it away after the checks and put another one,
/// holding a fake model, in its place. A folder that cannot be looked at
/// stops the job like a failed look at the folder itself (the error is
/// logged first, as the load does). The refused folder's path goes to the
/// log only, which names `models_dir` already.
fn check_chain(folder: &Path) -> Result<(), DownloadError> {
    let found = os_fs::folder_chain(folder).map_err(|error| {
        log::line(&format!("download: models folder check failed: {error}"));
        DownloadError::of_look(IoOp::Stat)(error)
    })?;
    let (what, path, reason) = match found {
        ChainCheck::Kept => return Ok(()),
        ChainCheck::Open(path) => ("others can replace", path, UnsafeReason::FolderChain),
        ChainCheck::NoOwners(path) => (
            "ownership ignored or not a fixed disk",
            path,
            UnsafeReason::NoOwners,
        ),
        ChainCheck::Synced(path) => ("in a sync root", path, UnsafeReason::Synced),
    };
    log::line(&format!(
        "download: models folder refused; {what} {}",
        path.display()
    ));
    Err(DownloadError::UnsafeDestination { reason })
}

fn fetch_all(plan: &Plan, env: &JobEnv<'_>) -> Result<(), DownloadError> {
    let mut finished: u64 = 0;
    for item in plan.needed() {
        fetch_item(item, finished, env)?;
        finished += item.asset.size + item.asset.zip_entry.map_or(0, |entry| entry.size);
    }
    Ok(())
}

/// `finished` is the overall bytes of the items before this one.
fn fetch_item(item: &Item, finished: u64, env: &JobEnv<'_>) -> Result<(), DownloadError> {
    match (item.asset.zip_entry, zip_path(item)) {
        (Some(entry), Some(zip)) => {
            let result = download_stage(item, &zip, finished, env)
                .and_then(|file| extract_stage(item, entry, file, finished + item.asset.size, env));
            finish_zip(&zip, result)?;
        }
        _ => {
            download_stage(item, &item.dest, finished, env)?;
        }
    }
    log::line(&format!(
        "download: {} saved bytes={}",
        item.asset.id.as_str(),
        item.asset.final_size()
    ));
    Ok(())
}

fn download_stage(
    item: &Item,
    to: &Path,
    finished: u64,
    env: &JobEnv<'_>,
) -> Result<File, DownloadError> {
    let asset = item.asset;
    env.control.update(|snapshot| {
        snapshot.asset = Some(asset.id);
        snapshot.stage = Some(Stage::Downloading);
        snapshot.asset_done = 0;
        snapshot.asset_total = asset.size;
    });
    let mut on_bytes = |done: u64| progress(env.control, done, finished + done);
    let mut streaming = Streaming {
        control: env.control,
        on_bytes: &mut on_bytes,
        watchdog: Some(env.clock),
    };
    let expected = Expected {
        size: asset.size,
        sha256: asset.sha256,
    };
    fetch::download(env.transport, asset.url, expected, to, &mut streaming)
}

fn extract_stage(
    item: &Item,
    entry: ZipEntry,
    zip: File,
    finished: u64,
    env: &JobEnv<'_>,
) -> Result<(), DownloadError> {
    env.control.update(|snapshot| {
        snapshot.stage = Some(Stage::Extracting);
        snapshot.asset_done = 0;
        snapshot.asset_total = entry.size;
    });
    let mut on_bytes = |done: u64| progress(env.control, done, finished + done);
    let mut streaming = Streaming {
        control: env.control,
        on_bytes: &mut on_bytes,
        watchdog: None,
    };
    archive::extract(zip, entry, &item.dest, &mut streaming)
}

fn progress(control: &JobControl, asset_done: u64, overall_done: u64) {
    control.update(|snapshot| {
        snapshot.asset_done = asset_done;
        snapshot.overall_done = overall_done;
    });
}

/// Removes the zip after its extraction, whatever the outcome. A failed
/// removal is only logged: it does not turn a finished job into a failed
/// one, nor hide the extraction's own error.
pub(super) fn finish_zip(
    zip: &Path,
    result: Result<(), DownloadError>,
) -> Result<(), DownloadError> {
    if let Err(error) = fetch::remove_if_present(zip) {
        let outcome = if result.is_ok() { "done" } else { "failed" };
        log::line(&format!(
            "download: could not remove the zip kind={} extraction={outcome}",
            error.as_str()
        ));
    }
    result
}

/// The distinct folders of the destinations, in plan order. The free-space
/// check asks each about the whole job (in practice there is one: the
/// models folder).
fn folders(items: &[Item]) -> Result<Vec<PathBuf>, DownloadError> {
    let mut folders: Vec<PathBuf> = Vec::new();
    for item in items {
        // Config paths are absolute; a destination without a folder (`/`, or
        // a bare relative name) is not a file path this job may write.
        let Some(parent) = item
            .dest
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        else {
            return Err(DownloadError::UnsafeDestination {
                reason: UnsafeReason::NotFile,
            });
        };
        if !folders.iter().any(|known| known == parent) {
            folders.push(parent.to_path_buf());
        }
    }
    Ok(folders)
}

/// Files an earlier, interrupted job may have left for this item.
fn leftovers(item: &Item) -> Vec<PathBuf> {
    let mut paths = vec![fetch::part_path(&item.dest)];
    if let Some(zip) = zip_path(item) {
        paths.push(fetch::part_path(&zip));
        paths.push(zip);
    }
    paths
}

/// Where an item's zip is kept while it is extracted (next to the file).
fn zip_path(item: &Item) -> Option<PathBuf> {
    item.asset
        .zip_entry
        .map(|entry| item.dest.with_file_name(entry.zip_file_name))
}
