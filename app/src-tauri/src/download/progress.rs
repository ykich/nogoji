//! The job's state, shared with whoever polls it, and the cancel flag.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;

use super::assets::AssetId;
use super::error::DownloadError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobState {
    #[default]
    NotStarted,
    Running,
    /// Every planned file is in place.
    Done,
    /// Stopped by an error; `error` says which.
    Failed,
    /// Stopped by [`JobControl::cancel`]; `error` is `None`.
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Downloading,
    /// Taking the dictionary out of its zip.
    Extracting,
}

/// One poll's view of the job.
///
/// - `asset_done` / `asset_total` are for the current stage: the download
///   bytes while downloading, then the extracted bytes while extracting (so
///   they start again from 0 when `stage` switches).
/// - `overall_done` / `overall_total` cover the whole job, downloads plus
///   extraction ([`super::plan::Plan::work_bytes`]), and never go back. The
///   size to show as "download size" is `Plan::download_bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Snapshot {
    pub state: JobState,
    /// The file being fetched (the last one, once the job has stopped).
    pub asset: Option<AssetId>,
    pub stage: Option<Stage>,
    pub asset_done: u64,
    pub asset_total: u64,
    pub overall_done: u64,
    pub overall_total: u64,
    /// Set when `state` is `Failed`.
    pub error: Option<DownloadError>,
}

#[cfg(test)]
type Observer = Box<dyn Fn(&Snapshot) + Send + Sync>;

/// Cancel flag and progress of one job. Clones share both; the job thread
/// writes, the window polls [`JobControl::snapshot`]. Each job gets its own
/// (see [`super::job::start`]), so a cancel never carries over.
#[derive(Clone, Default)]
pub struct JobControl {
    cancel: Arc<AtomicBool>,
    snapshot: Arc<Mutex<Snapshot>>,
    #[cfg(test)]
    observer: Arc<std::sync::OnceLock<Observer>>,
}

impl JobControl {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the job to stop. It stops before its next chunk or request.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Snapshot {
        *self.lock()
    }

    pub(super) fn update(&self, change: impl FnOnce(&mut Snapshot)) {
        let mut guard = self.lock();
        change(&mut guard);
        #[cfg(test)]
        {
            let snapshot = *guard;
            drop(guard);
            if let Some(observer) = self.observer.get() {
                observer(&snapshot);
            }
        }
    }

    /// Tests only: called with every new snapshot, outside the lock.
    #[cfg(test)]
    pub(super) fn observe(&self, observer: impl Fn(&Snapshot) + Send + Sync + 'static) {
        // One observer per control; a second is ignored.
        let _ = self.observer.set(Box::new(observer));
    }

    fn lock(&self) -> MutexGuard<'_, Snapshot> {
        // A panic while holding the lock leaves a plain value; keep using it.
        self.snapshot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
