//! Right before Cmd+V: is the input field in focus still the one the text
//! was copied from? If the user moved on (say from a mail's body to its
//! subject), the paste stops and the fixed text stays on the clipboard.
//!
//! The rule, as one pure function so it is tested without the OS:
//! - the field could not be read at the copy: paste as before this check;
//! - it was, and the same field is in focus again: paste;
//! - another field is in focus: stop ([`PasteAbort::FieldChanged`]);
//! - the field cannot be read now: stop ([`PasteAbort::FieldUnknown`]).
//!
//! Focus may come back to the field a little after the app is frontmost
//! again, so the paste looks again for up to [`FIELD_WAIT_LIMIT`] while it
//! sees another field or none.

use std::time::Duration;

use super::PasteAbort;
use crate::platform::FieldMatch;

/// How long the paste keeps looking for the copy's field.
pub const FIELD_WAIT_LIMIT: Duration = Duration::from_millis(300);
/// Pause between two looks.
pub const FIELD_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// Longest one look may take, assumed from the OS timeouts (not enforced
/// here). macOS: two Accessibility calls (the focused element, then its
/// role for the log), each with the 0.5 s messaging timeout. Windows: one
/// UI Automation request (the focused element with its process, RuntimeId
/// and control type cached) whose connection and transaction timeouts are
/// each 500 ms, so at worst their sum. Creating the automation object
/// comes on top and is not counted in this estimate. Where those timeouts
/// cannot be set, the defaults (connection 2 s, transaction 20 s) stay and
/// this bound does not hold (logged once).
pub const FIELD_LOOK_LIMIT: Duration = Duration::from_millis(1_000);
/// Upper bound of the whole check, for a quit that waits for the flow. A
/// look starts only while less than [`FIELD_WAIT_LIMIT`] has passed when
/// the one before it ended, so the last one starts before the limit plus
/// one [`FIELD_POLL_INTERVAL`], and may then take [`FIELD_LOOK_LIMIT`].
pub const FIELD_CHECK_LIMIT: Duration = FIELD_WAIT_LIMIT
    .saturating_add(FIELD_POLL_INTERVAL)
    .saturating_add(FIELD_LOOK_LIMIT);

/// What the check found. Logged as `field_check=…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldCheck {
    /// No field was read at the copy, so nothing is compared.
    CopyUnreadable,
    Same,
    Different,
    /// The field was read at the copy but cannot be read now.
    Unreadable,
}

impl FieldCheck {
    pub fn log_name(self) -> &'static str {
        match self {
            Self::CopyUnreadable => "copy-unreadable",
            Self::Same => "same",
            Self::Different => "different",
            Self::Unreadable => "unreadable",
        }
    }

    /// Why the paste stops, or `None` when it goes ahead.
    pub fn abort(self) -> Option<PasteAbort> {
        match self {
            Self::CopyUnreadable | Self::Same => None,
            Self::Different => Some(PasteAbort::FieldChanged),
            Self::Unreadable => Some(PasteAbort::FieldUnknown),
        }
    }
}

/// The one log line per paste. The roles are already made loggable
/// (`os::loggable_role`): role names only, never values or titles.
pub fn check_log_line(
    check: FieldCheck,
    copy_role: &str,
    now_role: &str,
    waited_ms: u128,
) -> String {
    format!(
        "field_check={} copy_role={copy_role} now_role={now_role} waited_ms={waited_ms}",
        check.log_name()
    )
}

/// Compares the field in focus now (`probe`) with `at_copy`, looking again
/// every [`FIELD_POLL_INTERVAL`] until it is the same or [`FIELD_WAIT_LIMIT`]
/// has passed (`elapsed`, since the check began); the last look decides.
/// `sleep` waits between looks.
pub fn check_field<F>(
    at_copy: Option<&F>,
    mut probe: impl FnMut(&F) -> FieldMatch,
    mut elapsed: impl FnMut() -> Duration,
    mut sleep: impl FnMut(Duration),
) -> FieldCheck {
    let Some(at_copy) = at_copy else {
        return FieldCheck::CopyUnreadable;
    };
    loop {
        let found = probe(at_copy);
        if found == FieldMatch::Same || elapsed() >= FIELD_WAIT_LIMIT {
            return match found {
                FieldMatch::Same => FieldCheck::Same,
                FieldMatch::Different => FieldCheck::Different,
                FieldMatch::Unreadable => FieldCheck::Unreadable,
            };
        }
        sleep(FIELD_POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A field as the copy saw it; the tests only need something to point at.
    struct Field;

    /// Runs the check with a fake clock: each sleep moves it, and look `n`
    /// takes `look_takes(n)`. Returns the result, the number of looks and
    /// the time on the clock at the end.
    fn run(
        at_copy: Option<&Field>,
        looks: &[FieldMatch],
        look_takes: impl Fn(usize) -> Duration,
    ) -> (FieldCheck, usize, Duration) {
        let (result, count, end, _) = run_timed(at_copy, looks, look_takes);
        (result, count, end)
    }

    /// [`run`], also returning when the last look started.
    fn run_timed(
        at_copy: Option<&Field>,
        looks: &[FieldMatch],
        look_takes: impl Fn(usize) -> Duration,
    ) -> (FieldCheck, usize, Duration, Duration) {
        let clock = Cell::new(Duration::ZERO);
        let count = Cell::new(0);
        let last_start = Cell::new(Duration::ZERO);
        let result = check_field(
            at_copy,
            |_field| {
                let index = count.get();
                count.set(index + 1);
                last_start.set(clock.get());
                clock.set(clock.get() + look_takes(index));
                // After the scripted looks, the last one repeats.
                looks[index.min(looks.len() - 1)]
            },
            || clock.get(),
            |pause| clock.set(clock.get() + pause),
        );
        (result, count.get(), clock.get(), last_start.get())
    }

    fn instant(_look: usize) -> Duration {
        Duration::ZERO
    }

    #[test]
    fn a_field_not_read_at_the_copy_pastes_as_before_without_looking() {
        let (result, looks, waited) = run(None, &[FieldMatch::Different], instant);
        assert_eq!(result, FieldCheck::CopyUnreadable);
        assert_eq!(looks, 0);
        assert_eq!(waited, Duration::ZERO);
        assert_eq!(result.abort(), None);
    }

    #[test]
    fn the_same_field_pastes_at_the_first_look() {
        let (result, looks, waited) = run(Some(&Field), &[FieldMatch::Same], instant);
        assert_eq!(result, FieldCheck::Same);
        assert_eq!(looks, 1);
        assert_eq!(waited, Duration::ZERO);
        assert_eq!(result.abort(), None);
    }

    #[test]
    fn another_field_stops_the_paste_after_the_wait() {
        let (result, looks, waited) = run(Some(&Field), &[FieldMatch::Different], instant);
        assert_eq!(result, FieldCheck::Different);
        assert_eq!(result.abort(), Some(PasteAbort::FieldChanged));
        assert!(looks > 1, "looked again: {looks}");
        assert!(waited >= FIELD_WAIT_LIMIT, "{waited:?}");
        assert!(
            waited < FIELD_WAIT_LIMIT + FIELD_POLL_INTERVAL,
            "{waited:?}"
        );
    }

    #[test]
    fn a_field_that_cannot_be_read_now_stops_the_paste_after_the_wait() {
        let (result, looks, waited) = run(Some(&Field), &[FieldMatch::Unreadable], instant);
        assert_eq!(result, FieldCheck::Unreadable);
        assert_eq!(result.abort(), Some(PasteAbort::FieldUnknown));
        assert!(looks > 1, "looked again: {looks}");
        assert!(waited >= FIELD_WAIT_LIMIT, "{waited:?}");
    }

    #[test]
    fn focus_that_comes_back_late_still_pastes() {
        let looks = [
            FieldMatch::Unreadable,
            FieldMatch::Different,
            FieldMatch::Same,
        ];
        let (result, count, waited) = run(Some(&Field), &looks, instant);
        assert_eq!(result, FieldCheck::Same);
        assert_eq!(count, 3);
        assert_eq!(waited, FIELD_POLL_INTERVAL * 2);
    }

    #[test]
    fn the_last_look_decides_between_another_field_and_none() {
        let looks = [FieldMatch::Different, FieldMatch::Unreadable];
        let (result, _, _) = run(Some(&Field), &looks, instant);
        assert_eq!(result, FieldCheck::Unreadable);
        let looks = [FieldMatch::Unreadable, FieldMatch::Different];
        let (result, _, _) = run(Some(&Field), &looks, instant);
        assert_eq!(result, FieldCheck::Different);
    }

    /// The limit is time, not a number of looks: an app that holds each
    /// look for its whole timeout is asked once more at most.
    #[test]
    fn a_slow_app_is_not_asked_past_the_limit() {
        let slow = Duration::from_millis(500);
        let (result, looks, waited) = run(Some(&Field), &[FieldMatch::Unreadable], |_| slow);
        assert_eq!(result, FieldCheck::Unreadable);
        assert_eq!(looks, 1);
        assert!(waited <= FIELD_CHECK_LIMIT, "{waited:?}");
    }

    /// Worst case: quick looks that each end just short of the next
    /// interval, so the last one starts after the limit (but less than one
    /// interval after it), and that last one is as slow as a look may be.
    #[test]
    fn quick_looks_then_one_slow_look_stay_within_the_check_bound() {
        let quick = FIELD_POLL_INTERVAL - Duration::from_millis(1);
        // Look `n` starts at n * (quick + interval); the first to start at
        // or past the limit is the last one.
        let step = quick + FIELD_POLL_INTERVAL;
        let last = FIELD_WAIT_LIMIT.as_millis().div_ceil(step.as_millis());
        let last = usize::try_from(last).expect("small");
        let takes = |look: usize| {
            if look == last {
                FIELD_LOOK_LIMIT
            } else {
                quick
            }
        };
        let (result, count, end, last_start) =
            run_timed(Some(&Field), &[FieldMatch::Different], takes);
        assert_eq!(result, FieldCheck::Different);
        assert_eq!(count, last + 1);
        assert!(last_start >= FIELD_WAIT_LIMIT, "{last_start:?}");
        assert!(
            last_start < FIELD_WAIT_LIMIT + FIELD_POLL_INTERVAL,
            "{last_start:?}"
        );
        assert!(end <= FIELD_CHECK_LIMIT, "{end:?} > {FIELD_CHECK_LIMIT:?}");
    }

    #[test]
    fn the_check_bound_covers_one_slow_look_after_the_wait() {
        assert_eq!(
            FIELD_CHECK_LIMIT,
            FIELD_WAIT_LIMIT + FIELD_POLL_INTERVAL + FIELD_LOOK_LIMIT
        );
        // One look on macOS: the focused element, then its role, each with
        // the 0.5 s Accessibility timeout; on Windows, one UI Automation
        // request with the 500 ms timeouts.
        assert!(FIELD_LOOK_LIMIT >= Duration::from_millis(1_000));
        assert!(FIELD_POLL_INTERVAL < FIELD_WAIT_LIMIT);
    }

    #[test]
    fn the_log_line_carries_the_result_both_roles_and_the_wait() {
        assert_eq!(
            check_log_line(FieldCheck::Different, "AXWebArea", "AXTextArea", 300),
            "field_check=different copy_role=AXWebArea now_role=AXTextArea waited_ms=300"
        );
        assert_eq!(
            check_log_line(FieldCheck::CopyUnreadable, "<none>", "<none>", 0),
            "field_check=copy-unreadable copy_role=<none> now_role=<none> waited_ms=0"
        );
    }

    #[test]
    fn each_result_has_its_own_log_name() {
        let names = [
            FieldCheck::CopyUnreadable,
            FieldCheck::Same,
            FieldCheck::Different,
            FieldCheck::Unreadable,
        ]
        .map(FieldCheck::log_name);
        assert_eq!(
            names,
            ["copy-unreadable", "same", "different", "unreadable"]
        );
    }
}
