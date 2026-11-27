//! State machine of one proofread flow. Pure: no OS access, no threads.
//!
//! ```text
//! Idle -> Capturing -> Proofreading -> Showing -> Applying   -> Idle
//!              |             |            |
//!              +-------------+------------+--> Cancelling -> Idle
//! ```
//!
//! Only `SessionEnded` (sent when the session thread is done) returns to
//! `Idle`, so a new flow can never start while the previous thread runs.
//!
//! Every request from the outside (hotkey, Enter, Esc) goes through
//! [`transition`], so a request that makes no sense in the current phase is
//! dropped in exactly one place.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No flow is running; the hotkey is accepted.
    Idle,
    /// Cmd+C was sent; waiting for the selection. No window yet.
    Capturing,
    /// The window shows 「修正しています…」.
    Proofreading,
    /// The window shows the result. `changed == false` means 「修正なし」.
    Showing { changed: bool },
    /// Enter was pressed: pasting and restoring the clipboard.
    Applying,
    /// Esc was pressed, 「修正なし」 was closed, or nothing was captured:
    /// the session thread is cleaning up.
    Cancelling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    HotkeyPressed,
    CaptureSucceeded,
    CaptureFailed,
    /// The model worker cannot proofread (load failed); nothing is copied.
    EngineUnavailable,
    ProofreadFinished {
        changed: bool,
    },
    ApplyRequested,
    /// 「手で修正する」: paste the user's correction (recorded first if checked).
    RecordRequested,
    CancelRequested,
    /// The flow's thread is done, whatever the outcome.
    SessionEnded,
}

/// What the caller must do after a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The event does not apply in this phase; drop it.
    None,
    StartCapture,
    /// A flow is already on screen; bring its window forward.
    FocusWindow,
    ShowProgress,
    ShowResult,
    Apply,
    /// Record the correction and paste it (an apply with the user's text).
    Record,
    Cancel,
}

pub fn transition(phase: Phase, event: Event) -> (Phase, Effect) {
    use Effect as Fx;
    use Event as Ev;
    match (phase, event) {
        (Phase::Idle, Ev::HotkeyPressed) => (Phase::Capturing, Fx::StartCapture),
        (Phase::Proofreading | Phase::Showing { .. }, Ev::HotkeyPressed) => {
            (phase, Fx::FocusWindow)
        }

        (Phase::Capturing, Ev::CaptureSucceeded) => (Phase::Proofreading, Fx::ShowProgress),
        // No window was shown, so there is nothing to close.
        (Phase::Capturing, Ev::CaptureFailed) => (Phase::Cancelling, Fx::None),
        (Phase::Capturing, Ev::EngineUnavailable) => {
            (Phase::Showing { changed: false }, Fx::ShowResult)
        }
        // Only a quit can ask this (no window yet). The capture runs to its
        // end; the session then drops the selection instead of showing it.
        (Phase::Capturing, Ev::CancelRequested) => (Phase::Cancelling, Fx::Cancel),

        (Phase::Proofreading, Ev::ProofreadFinished { changed }) => {
            (Phase::Showing { changed }, Fx::ShowResult)
        }
        (Phase::Proofreading, Ev::CancelRequested) => (Phase::Cancelling, Fx::Cancel),

        (Phase::Showing { changed: true }, Ev::ApplyRequested) => (Phase::Applying, Fx::Apply),
        // 「修正なし」: Enter and Esc both just close.
        (Phase::Showing { changed: false }, Ev::ApplyRequested) => (Phase::Cancelling, Fx::Cancel),
        (Phase::Showing { .. }, Ev::CancelRequested) => (Phase::Cancelling, Fx::Cancel),
        (Phase::Showing { .. }, Ev::RecordRequested) => (Phase::Applying, Fx::Record),

        (_, Ev::SessionEnded) => (Phase::Idle, Fx::None),
        _ => (phase, Fx::None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_PHASES: [Phase; 7] = [
        Phase::Idle,
        Phase::Capturing,
        Phase::Proofreading,
        Phase::Showing { changed: true },
        Phase::Showing { changed: false },
        Phase::Applying,
        Phase::Cancelling,
    ];

    fn run(events: &[Event]) -> (Phase, Vec<Effect>) {
        events
            .iter()
            .fold((Phase::Idle, Vec::new()), |(phase, mut effects), event| {
                let (next, effect) = transition(phase, *event);
                effects.push(effect);
                (next, effects)
            })
    }

    #[test]
    fn happy_path_applies_and_returns_to_idle() {
        let (phase, effects) = run(&[
            Event::HotkeyPressed,
            Event::CaptureSucceeded,
            Event::ProofreadFinished { changed: true },
            Event::ApplyRequested,
            Event::SessionEnded,
        ]);
        assert_eq!(phase, Phase::Idle);
        assert_eq!(
            effects,
            [
                Effect::StartCapture,
                Effect::ShowProgress,
                Effect::ShowResult,
                Effect::Apply,
                Effect::None
            ]
        );
    }

    #[test]
    fn nothing_captured_returns_to_idle_without_a_window() {
        let (phase, effects) = run(&[
            Event::HotkeyPressed,
            Event::CaptureFailed,
            Event::SessionEnded,
        ]);
        assert_eq!(phase, Phase::Idle);
        assert_eq!(effects, [Effect::StartCapture, Effect::None, Effect::None]);
    }

    /// The session thread still runs between a failed capture and
    /// `SessionEnded`; a second session must not start in that gap.
    #[test]
    fn hotkey_after_a_failed_capture_waits_for_the_session_to_end() {
        let (phase, effects) = run(&[
            Event::HotkeyPressed,
            Event::CaptureFailed,
            Event::HotkeyPressed,
        ]);
        assert_ne!(phase, Phase::Idle);
        assert_eq!(effects.last(), Some(&Effect::None));
    }

    #[test]
    fn cancel_while_proofreading_stops_the_flow() {
        let (phase, effects) = run(&[
            Event::HotkeyPressed,
            Event::CaptureSucceeded,
            Event::CancelRequested,
        ]);
        assert_eq!(phase, Phase::Cancelling);
        assert_eq!(effects.last(), Some(&Effect::Cancel));
    }

    /// A quit while Cmd+C is in flight: the capture must not open the window,
    /// so the session drops the selection and the guard restores.
    #[test]
    fn cancel_while_capturing_keeps_the_window_closed() {
        let (phase, effects) = run(&[
            Event::HotkeyPressed,
            Event::CancelRequested,
            Event::CaptureSucceeded,
        ]);
        assert_eq!(phase, Phase::Cancelling);
        assert_eq!(
            effects,
            [Effect::StartCapture, Effect::Cancel, Effect::None],
            "no ShowProgress after the cancel"
        );
        assert_eq!(
            transition(phase, Event::SessionEnded),
            (Phase::Idle, Effect::None)
        );
    }

    /// The models could not be loaded: no Cmd+C is sent, the window shows
    /// the reason, and Enter / Esc close it like 「修正なし」.
    #[test]
    fn an_unavailable_engine_shows_the_reason_without_capturing() {
        let (phase, effects) = run(&[Event::HotkeyPressed, Event::EngineUnavailable]);
        assert_eq!(phase, Phase::Showing { changed: false });
        assert_eq!(effects, [Effect::StartCapture, Effect::ShowResult]);
        assert_eq!(
            transition(phase, Event::ApplyRequested),
            (Phase::Cancelling, Effect::Cancel)
        );
    }

    #[test]
    fn engine_unavailable_is_ignored_outside_capturing() {
        for phase in ALL_PHASES
            .into_iter()
            .filter(|phase| *phase != Phase::Capturing)
        {
            assert_eq!(
                transition(phase, Event::EngineUnavailable),
                (phase, Effect::None)
            );
        }
    }

    /// Recording works from the diff and from 「修正なし」 alike.
    #[test]
    fn record_is_accepted_whenever_a_result_is_showing() {
        for changed in [true, false] {
            assert_eq!(
                transition(Phase::Showing { changed }, Event::RecordRequested),
                (Phase::Applying, Effect::Record)
            );
        }
    }

    #[test]
    fn record_is_ignored_unless_a_result_is_showing() {
        for phase in [
            Phase::Idle,
            Phase::Capturing,
            Phase::Proofreading,
            Phase::Applying,
            Phase::Cancelling,
        ] {
            assert_eq!(
                transition(phase, Event::RecordRequested),
                (phase, Effect::None)
            );
        }
    }

    #[test]
    fn result_arriving_after_cancel_is_dropped() {
        let (phase, effect) = transition(
            Phase::Cancelling,
            Event::ProofreadFinished { changed: true },
        );
        assert_eq!((phase, effect), (Phase::Cancelling, Effect::None));
    }

    #[test]
    fn cancel_while_showing_the_result() {
        let (phase, effect) = transition(Phase::Showing { changed: true }, Event::CancelRequested);
        assert_eq!((phase, effect), (Phase::Cancelling, Effect::Cancel));
    }

    #[test]
    fn unchanged_result_closes_on_enter_and_on_escape() {
        for event in [Event::ApplyRequested, Event::CancelRequested] {
            let (phase, effect) = transition(Phase::Showing { changed: false }, event);
            assert_eq!((phase, effect), (Phase::Cancelling, Effect::Cancel));
        }
    }

    #[test]
    fn apply_is_ignored_unless_a_changed_result_is_showing() {
        for phase in [
            Phase::Idle,
            Phase::Capturing,
            Phase::Proofreading,
            Phase::Applying,
            Phase::Cancelling,
        ] {
            assert_eq!(
                transition(phase, Event::ApplyRequested),
                (phase, Effect::None)
            );
        }
    }

    #[test]
    fn cancel_is_ignored_when_there_is_nothing_to_cancel() {
        for phase in [Phase::Idle, Phase::Applying, Phase::Cancelling] {
            assert_eq!(
                transition(phase, Event::CancelRequested),
                (phase, Effect::None)
            );
        }
    }

    #[test]
    fn hotkey_during_a_flow_never_starts_a_second_one() {
        for phase in ALL_PHASES.into_iter().filter(|phase| *phase != Phase::Idle) {
            let (next, effect) = transition(phase, Event::HotkeyPressed);
            assert_eq!(next, phase);
            assert_ne!(effect, Effect::StartCapture);
        }
    }

    #[test]
    fn hotkey_while_the_window_is_up_focuses_it() {
        for phase in [Phase::Proofreading, Phase::Showing { changed: true }] {
            assert_eq!(
                transition(phase, Event::HotkeyPressed),
                (phase, Effect::FocusWindow)
            );
        }
    }

    #[test]
    fn session_end_always_returns_to_idle() {
        for phase in ALL_PHASES {
            assert_eq!(
                transition(phase, Event::SessionEnded),
                (Phase::Idle, Effect::None)
            );
        }
    }
}
