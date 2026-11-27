//! The decisions behind `refresh`, `start` and the hotkey. Pure: the caller
//! reads the inputs under the `Onboarding` lock and acts on the answer
//! before it lets go, so each decision is atomic.

use std::time::{Duration, Instant};

use crate::download::progress::{JobState, Snapshot};

/// What `refresh` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// The worker has been started already (or never waited).
    Closed,
    /// Files are still missing: keep waiting.
    Open,
    /// Nothing is missing: start the worker now.
    StartWorker,
    /// Nothing is missing, but a quit is under way: leave the worker
    /// unstarted (it would only make the quit wait for its load).
    HoldForQuit,
}

/// `waiting`: the worker's spec is still held. `nothing_missing`: the plan
/// is empty. `quitting`: an exit request has been accepted.
pub fn refresh_action(waiting: bool, nothing_missing: bool, quitting: bool) -> Refresh {
    match (waiting, nothing_missing, quitting) {
        (false, _, _) => Refresh::Closed,
        (true, false, _) => Refresh::Open,
        (true, true, true) => Refresh::HoldForQuit,
        (true, true, false) => Refresh::StartWorker,
    }
}

/// What 「ダウンロードする」 / 「もう一度」 does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAction {
    /// The worker runs already: report Done.
    Done,
    /// The files appeared meanwhile: start the worker and report Done.
    StartWorker,
    /// Start a download job for what is missing.
    StartJob,
    /// A job runs already: refuse with `already-running`.
    AlreadyRunning,
    /// A quit is under way: start nothing, report the current state.
    Ignore,
}

pub fn start_action(
    waiting: bool,
    nothing_missing: bool,
    running: bool,
    quitting: bool,
) -> StartAction {
    match refresh_action(waiting, nothing_missing, quitting) {
        Refresh::Closed => StartAction::Done,
        Refresh::StartWorker => StartAction::StartWorker,
        Refresh::HoldForQuit => StartAction::Ignore,
        Refresh::Open if quitting => StartAction::Ignore,
        Refresh::Open if running => StartAction::AlreadyRunning,
        Refresh::Open => StartAction::StartJob,
    }
}

/// After an exit request was allowed: whether a download must be stopped
/// first. A start that slipped in before the decision has its job recorded
/// by then (it ran under the `Onboarding` lock), and any later start sees
/// the quit and is ignored ([`start_action`]). Only the first request
/// checks: the exit that follows the stop goes through even if the job
/// would not stop in time.
pub fn stop_download_before_exit(first_request: bool, allowed: bool, running: bool) -> bool {
    first_request && allowed && running
}

/// What the hotkey does while the worker waits for files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    /// No files missing: the usual flow.
    Proofread,
    /// Show the first-run window instead.
    OpenWindow,
    /// Taken, but no window (`NOGOJI_NO_DIALOGS`): nothing is copied and no
    /// dialog appears.
    Suppressed,
}

pub fn hotkey_action(gate_open: bool, dialogs_off: bool) -> Hotkey {
    match (gate_open, dialogs_off) {
        (false, _) => Hotkey::Proofread,
        (true, false) => Hotkey::OpenWindow,
        (true, true) => Hotkey::Suppressed,
    }
}

pub fn is_running(snapshot: Option<Snapshot>) -> bool {
    snapshot.is_some_and(|snapshot| snapshot.state == JobState::Running)
}

/// What the window shows as the download's state.
///
/// - Once the worker has started: `Done` (also when the files were placed by
///   hand and no job ran).
/// - While it waits: the last job's snapshot, except that a `Done` job is
///   shown as `NotStarted` (something is still missing, so the consent part
///   comes back with its 「ダウンロードする」).
pub fn download_view(job: Option<Snapshot>, gate_open: bool) -> Snapshot {
    let snapshot = job.unwrap_or_default();
    let state = match (gate_open, snapshot.state) {
        (false, _) => JobState::Done,
        (true, JobState::Done) => JobState::NotStarted,
        (true, state) => state,
    };
    Snapshot {
        state,
        error: if state == JobState::Failed {
            snapshot.error
        } else {
            None
        },
        ..snapshot
    }
}

/// Polls `running` every `step` until it is false or `limit` has passed.
/// True when it stopped in time.
pub fn wait_until_stopped(running: impl Fn() -> bool, limit: Duration, step: Duration) -> bool {
    let started = Instant::now();
    while running() {
        if started.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(step);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::download::assets::AssetId;
    use crate::download::error::DownloadError;

    fn with(state: JobState) -> Snapshot {
        Snapshot {
            state,
            asset: Some(AssetId::Proofread),
            overall_done: 5,
            overall_total: 10,
            ..Snapshot::default()
        }
    }

    #[test]
    fn refresh_starts_the_worker_only_when_waiting_complete_and_not_quitting() {
        assert_eq!(refresh_action(false, true, false), Refresh::Closed);
        assert_eq!(refresh_action(false, false, true), Refresh::Closed);
        assert_eq!(refresh_action(true, false, false), Refresh::Open);
        assert_eq!(refresh_action(true, false, true), Refresh::Open);
        assert_eq!(refresh_action(true, true, false), Refresh::StartWorker);
        assert_eq!(refresh_action(true, true, true), Refresh::HoldForQuit);
    }

    #[test]
    fn start_downloads_only_what_is_missing_and_never_twice() {
        assert_eq!(
            start_action(true, false, false, false),
            StartAction::StartJob
        );
        assert_eq!(
            start_action(true, false, true, false),
            StartAction::AlreadyRunning
        );
    }

    #[test]
    fn start_after_the_gate_closed_reports_done() {
        assert_eq!(start_action(false, false, false, false), StartAction::Done);
        assert_eq!(start_action(false, true, true, false), StartAction::Done);
        assert_eq!(
            start_action(true, true, false, false),
            StartAction::StartWorker
        );
    }

    #[test]
    fn start_during_a_quit_starts_nothing() {
        assert_eq!(start_action(true, false, false, true), StartAction::Ignore);
        assert_eq!(start_action(true, true, false, true), StartAction::Ignore);
    }

    /// Once a quit has been approved, 「ダウンロードする」 starts nothing,
    /// whatever is missing or running.
    #[test]
    fn a_start_after_the_quit_was_approved_is_ignored() {
        for (nothing_missing, running) in [(false, false), (false, true), (true, false)] {
            assert_eq!(
                start_action(true, nothing_missing, running, true),
                StartAction::Ignore,
                "{nothing_missing} {running}"
            );
        }
    }

    #[test]
    fn an_allowed_exit_stops_a_download_that_slipped_in_once() {
        assert!(stop_download_before_exit(true, true, true));
        assert!(!stop_download_before_exit(true, true, false));
        assert!(!stop_download_before_exit(true, false, true));
        // The exit after the stop goes through, stopped in time or not.
        assert!(!stop_download_before_exit(false, true, true));
    }

    #[test]
    fn the_hotkey_is_taken_while_files_are_missing_even_without_dialogs() {
        assert_eq!(hotkey_action(false, false), Hotkey::Proofread);
        assert_eq!(hotkey_action(false, true), Hotkey::Proofread);
        assert_eq!(hotkey_action(true, false), Hotkey::OpenWindow);
        assert_eq!(hotkey_action(true, true), Hotkey::Suppressed);
    }

    #[test]
    fn a_job_counts_as_running_only_while_its_snapshot_says_so() {
        assert!(!is_running(None));
        assert!(is_running(Some(with(JobState::Running))));
        for state in [
            JobState::NotStarted,
            JobState::Done,
            JobState::Failed,
            JobState::Cancelled,
        ] {
            assert!(!is_running(Some(with(state))), "{state:?}");
        }
    }

    #[test]
    fn before_any_job_the_download_has_not_started() {
        assert_eq!(download_view(None, true).state, JobState::NotStarted);
    }

    #[test]
    fn while_the_worker_waits_a_job_is_shown_as_it_is() {
        assert_eq!(
            download_view(Some(with(JobState::Running)), true),
            with(JobState::Running)
        );
        let failed = Snapshot {
            error: Some(DownloadError::HashMismatch),
            ..with(JobState::Failed)
        };
        assert_eq!(download_view(Some(failed), true), failed);
    }

    /// A finished job while something is still missing offers the button
    /// again instead of a 「閉じる」-only page.
    #[test]
    fn a_done_job_with_files_still_missing_is_shown_as_not_started() {
        let view = download_view(Some(with(JobState::Done)), true);
        assert_eq!(view.state, JobState::NotStarted);
    }

    #[test]
    fn once_the_worker_started_the_download_counts_as_done() {
        assert_eq!(download_view(None, false).state, JobState::Done);
        let failed = Snapshot {
            error: Some(DownloadError::HashMismatch),
            ..with(JobState::Failed)
        };
        let view = download_view(Some(failed), false);
        assert_eq!((view.state, view.error), (JobState::Done, None));
    }

    #[test]
    fn waiting_ends_as_soon_as_the_job_stops() {
        let polls = Cell::new(0);
        let stopped = wait_until_stopped(
            || {
                polls.set(polls.get() + 1);
                polls.get() < 3
            },
            Duration::from_secs(5),
            Duration::from_millis(1),
        );
        assert!(stopped);
        assert_eq!(polls.get(), 3);
    }

    #[test]
    fn waiting_gives_up_at_the_limit() {
        let stopped =
            wait_until_stopped(|| true, Duration::from_millis(20), Duration::from_millis(5));
        assert!(!stopped);
    }
}
