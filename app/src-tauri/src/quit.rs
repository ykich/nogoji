//! Quitting while a flow runs. Pure: no OS access, no threads.
//!
//! A quit request (menu 「終了」, Cmd+Q) must not kill a running flow,
//! because the flow's thread still holds the user's clipboard snapshot. So:
//!
//! ```text
//! Running --quit, flow idle--------------------------> Approved (exit now)
//! Running --quit, flow busy--> WaitingForSession --session ended or timeout--> Approved
//! ```
//!
//! While waiting, further quit requests and the hotkey are ignored.

use std::time::Duration;

use crate::state::Phase;

/// Slack on top of the longest flow, for the main-thread hops in between.
pub const QUIT_WAIT_MARGIN: Duration = Duration::from_secs(1);

/// Upper bounds of the steps a flow may still have to run through after a
/// quit was requested. Cancel does not interrupt capture or paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowLimits {
    pub key_release: Duration,
    /// Copy timeout plus the late-copy grace and the settle rounds.
    pub copy_wait: Duration,
    pub refocus: Duration,
    pub paste_delay: Duration,
    pub restore_delay: Duration,
    /// Reading the input field before Cmd+C, and the check that it is
    /// still the same right before Cmd+V (`textio::field::FIELD_CHECK_LIMIT`
    /// bounds each).
    pub field_check: Duration,
    /// The longest "paste aborted" notice, shown after a failed paste.
    pub notice: Duration,
}

/// How long a quit waits for a running flow: the longer of "capture, then
/// close" and "refocus, field check, paste, restore (and maybe the abort
/// notice)", plus
/// [`QUIT_WAIT_MARGIN`].
pub fn wait_limit(limits: &FlowLimits) -> Duration {
    // The field is also read once before Cmd+C; `field_check` bounds that.
    let capture_then_close =
        limits.key_release + limits.field_check + limits.copy_wait + limits.refocus;
    let paste = limits.refocus
        + limits.key_release
        + limits.paste_delay
        + limits.field_check
        + limits.restore_delay
        + limits.notice;
    capture_then_close.max(paste) + QUIT_WAIT_MARGIN
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitState {
    /// No quit was requested.
    Running,
    /// A flow is being cancelled so its clipboard guard can restore.
    WaitingForSession,
    /// The next exit request goes through.
    Approved,
}

/// What to do with one exit request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitDecision {
    /// Let the app exit now.
    Allow,
    /// Prevent the exit, cancel the flow, and exit once it has ended.
    CancelAndWait,
    /// Prevent the exit; a wait started earlier will exit later.
    KeepWaiting,
}

pub fn on_exit_request(
    quit: QuitState,
    phase: Phase,
    worker_running: bool,
) -> (QuitState, ExitDecision) {
    match (quit, phase) {
        (QuitState::Approved, _) => (QuitState::Approved, ExitDecision::Allow),
        (QuitState::Running, Phase::Idle) if !worker_running => {
            (QuitState::Approved, ExitDecision::Allow)
        }
        (QuitState::WaitingForSession, _) => {
            (QuitState::WaitingForSession, ExitDecision::KeepWaiting)
        }
        (QuitState::Running, _) => (QuitState::WaitingForSession, ExitDecision::CancelAndWait),
    }
}

/// Longest a running model job may take to notice its cancel flag. Stage 1
/// checks per word and stage 2 per token, but the prompt is evaluated in
/// batches of up to 2048 tokens (`n_batch`) between checks.
pub const MODEL_CANCEL_LATENCY: Duration = Duration::from_secs(2);
/// Loading cannot be interrupted: the first load after a build takes about
/// 9 s (Metal shader compile), later ones 1-2 s.
pub const WORKER_LOAD_WAIT: Duration = Duration::from_secs(15);

/// What the model worker is doing when a quit has to wait for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerActivity {
    Loading,
    Busy,
    Idle,
}

/// How long a quit waits for the model worker to stop and drop its models.
pub fn worker_wait_limit(activity: WorkerActivity) -> Duration {
    match activity {
        WorkerActivity::Loading => WORKER_LOAD_WAIT,
        WorkerActivity::Busy => MODEL_CANCEL_LATENCY + QUIT_WAIT_MARGIN,
        WorkerActivity::Idle => QUIT_WAIT_MARGIN,
    }
}

/// A new flow may start only while no quit is pending: a flow cut off by
/// the exit would leave the copied selection in the clipboard.
pub fn hotkey_allowed(quit: QuitState) -> bool {
    quit == QuitState::Running
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSY_PHASES: [Phase; 6] = [
        Phase::Capturing,
        Phase::Proofreading,
        Phase::Showing { changed: true },
        Phase::Showing { changed: false },
        Phase::Applying,
        Phase::Cancelling,
    ];

    #[test]
    fn quit_with_no_flow_exits_immediately() {
        assert_eq!(
            on_exit_request(QuitState::Running, Phase::Idle, false),
            (QuitState::Approved, ExitDecision::Allow)
        );
    }

    /// The model worker must drop its models on its own thread before the
    /// process exits, even when no flow is running.
    #[test]
    fn quit_with_the_model_worker_running_waits_for_its_shutdown() {
        assert_eq!(
            on_exit_request(QuitState::Running, Phase::Idle, true),
            (QuitState::WaitingForSession, ExitDecision::CancelAndWait)
        );
        assert_eq!(
            on_exit_request(QuitState::Approved, Phase::Idle, true),
            (QuitState::Approved, ExitDecision::Allow)
        );
    }

    #[test]
    fn quit_during_a_flow_cancels_and_waits() {
        for phase in BUSY_PHASES {
            assert_eq!(
                on_exit_request(QuitState::Running, phase, false),
                (QuitState::WaitingForSession, ExitDecision::CancelAndWait),
                "{phase:?}"
            );
        }
    }

    #[test]
    fn repeated_quit_while_waiting_does_not_cut_the_wait_short() {
        for phase in BUSY_PHASES.into_iter().chain([Phase::Idle]) {
            assert_eq!(
                on_exit_request(QuitState::WaitingForSession, phase, false),
                (QuitState::WaitingForSession, ExitDecision::KeepWaiting),
                "{phase:?}"
            );
        }
    }

    #[test]
    fn approved_quit_always_exits() {
        for phase in BUSY_PHASES.into_iter().chain([Phase::Idle]) {
            assert_eq!(
                on_exit_request(QuitState::Approved, phase, false),
                (QuitState::Approved, ExitDecision::Allow),
                "{phase:?}"
            );
        }
    }

    /// H1: quit during Cmd+C. The cancel must be accepted (so the session
    /// drops the selection and restores) instead of silently ignored.
    #[test]
    fn quit_while_capturing_is_cancelled_before_the_window_opens() {
        use crate::state::{transition, Effect, Event};
        let (quit, decision) = on_exit_request(QuitState::Running, Phase::Capturing, false);
        assert_eq!(decision, ExitDecision::CancelAndWait);
        let (phase, effect) = transition(Phase::Capturing, Event::CancelRequested);
        assert_eq!(effect, Effect::Cancel);
        let (phase, effect) = transition(phase, Event::CaptureSucceeded);
        assert_ne!(effect, Effect::ShowProgress);
        assert!(!hotkey_allowed(quit));
        assert_eq!(transition(phase, Event::SessionEnded).0, Phase::Idle);
    }

    fn limits(paste_ms: u64, restore_ms: u64, copy_ms: u64) -> FlowLimits {
        FlowLimits {
            key_release: Duration::from_millis(2_000),
            copy_wait: Duration::from_millis(copy_ms),
            refocus: Duration::from_millis(1_000),
            paste_delay: Duration::from_millis(paste_ms),
            restore_delay: Duration::from_millis(restore_ms),
            field_check: Duration::ZERO,
            notice: Duration::from_millis(2_500),
        }
    }

    #[test]
    fn wait_limit_covers_the_field_check_before_cmd_v() {
        let without = limits(100, 300, 0);
        let with = FlowLimits {
            field_check: Duration::from_millis(1_300),
            ..without
        };
        assert_eq!(
            wait_limit(&with),
            wait_limit(&without) + Duration::from_millis(1_300)
        );
    }

    #[test]
    fn wait_limit_covers_a_full_paste() {
        // refocus 1000 + keys 2000 + paste 100 + restore 300 + notice 2500
        // + margin 1000
        // (capture side: keys 2000 + copy 0 + refocus 1000 = 3000, shorter)
        assert_eq!(
            wait_limit(&limits(100, 300, 0)),
            Duration::from_millis(6_900)
        );
    }

    #[test]
    fn wait_limit_covers_a_slow_capture() {
        // keys 2000 + copy 5000 + refocus 1000 + margin 1000
        // (paste side: 1000 + 2000 + 0 + 0 + notice 2500 = 5500, shorter)
        assert_eq!(
            wait_limit(&limits(0, 0, 5_000)),
            Duration::from_millis(9_000)
        );
    }

    #[test]
    fn wait_limit_grows_with_the_configured_delays() {
        assert!(wait_limit(&limits(5_000, 5_000, 500)) > wait_limit(&limits(100, 300, 500)));
    }

    #[test]
    fn worker_wait_covers_an_uninterruptible_load() {
        assert_eq!(worker_wait_limit(WorkerActivity::Loading), WORKER_LOAD_WAIT);
    }

    #[test]
    fn worker_wait_covers_the_cancel_latency_of_a_running_job() {
        assert_eq!(
            worker_wait_limit(WorkerActivity::Busy),
            MODEL_CANCEL_LATENCY + QUIT_WAIT_MARGIN
        );
        assert_eq!(worker_wait_limit(WorkerActivity::Idle), QUIT_WAIT_MARGIN);
        assert!(
            worker_wait_limit(WorkerActivity::Loading) > worker_wait_limit(WorkerActivity::Busy)
        );
    }

    #[test]
    fn hotkey_is_refused_once_a_quit_is_pending() {
        assert!(hotkey_allowed(QuitState::Running));
        assert!(!hotkey_allowed(QuitState::WaitingForSession));
        assert!(!hotkey_allowed(QuitState::Approved));
    }
}
