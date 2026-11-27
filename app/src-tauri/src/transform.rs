//! Dummy proofreader standing in for the model. Replaced in a later step.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Fixed typo -> correction pairs (same as the spike's `fix-demo`).
const FIX_DEMO_REPLACEMENTS: &[(&str, &str)] = &[
    ("いtも", "いつも"),
    ("こんにちわ", "こんにちは"),
    ("おねがいしmす", "おねがいします"),
];

/// Environment variable that overrides the artificial delay, in milliseconds.
/// Set it high (e.g. 5000) to test cancelling while 「修正しています…」 is shown.
pub const DUMMY_DELAY_ENV: &str = "NOGOJI_DUMMY_DELAY_MS";
pub const DEFAULT_DUMMY_DELAY: Duration = Duration::from_millis(600);
const MAX_DUMMY_DELAY_MS: u64 = 60_000;
/// How often the artificial delay checks for cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(20);

/// Environment variable that replaces the models with [`fix_demo`], to try
/// the flow without model files. Values: `1` or `true` (see `env::flag`).
pub const DUMMY_TRANSFORM_ENV: &str = "NOGOJI_DUMMY_TRANSFORM";

/// Whether the demo transform runs: requested by the environment, and only
/// honoured in debug builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoMode {
    Off,
    On,
    /// Requested, but this is a release build: the models are used.
    IgnoredInRelease,
}

pub fn demo_mode(requested: bool, debug_build: bool) -> DemoMode {
    match (requested, debug_build) {
        (false, _) => DemoMode::Off,
        (true, true) => DemoMode::On,
        (true, false) => DemoMode::IgnoredInRelease,
    }
}

/// Replaces the known demo typos; everything else is returned untouched.
pub fn fix_demo(input: &str) -> String {
    FIX_DEMO_REPLACEMENTS
        .iter()
        .fold(input.to_owned(), |text, (from, to)| text.replace(from, to))
}

/// Counts Unicode scalar values (not bytes). An emoji made of several
/// scalars (e.g. a family emoji joined with ZWJ) counts as several.
pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// Reads the artificial delay from the value of [`DUMMY_DELAY_ENV`].
/// Missing, malformed or too-large values fall back to the default.
pub fn dummy_delay(env_value: Option<&str>) -> Duration {
    env_value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|millis| *millis <= MAX_DUMMY_DELAY_MS)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_DUMMY_DELAY)
}

/// Waits `delay` (standing in for inference time), then proofreads.
/// Returns `None` as soon as `cancelled` is set.
pub fn proofread_cancellable(
    input: &str,
    delay: Duration,
    cancelled: &AtomicBool,
) -> Option<String> {
    let started = Instant::now();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let remaining = delay.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Some(fix_demo(input));
        }
        sleep(remaining.min(CANCEL_POLL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_demo_replaces_every_known_typo() {
        assert_eq!(
            fix_demo("いtもおねがいしmす。いtも。"),
            "いつもおねがいします。いつも。"
        );
        assert_eq!(fix_demo("こんにちわ"), "こんにちは");
    }

    #[test]
    fn fix_demo_leaves_clean_text_unchanged() {
        let input = "誤字のない文です。🙂　全角スペース\n二行目";
        assert_eq!(fix_demo(input), input);
    }

    #[test]
    fn char_count_counts_scalars_not_bytes() {
        assert_eq!(char_count(""), 0);
        assert_eq!(char_count("いつも"), 3);
        assert_eq!(char_count("a　b"), 3);
        assert_eq!(char_count("🙂"), 1);
        assert_eq!(char_count("行1\n行2"), 5);
    }

    #[test]
    fn the_demo_transform_is_for_debug_builds_only() {
        assert_eq!(demo_mode(true, true), DemoMode::On);
        assert_eq!(demo_mode(true, false), DemoMode::IgnoredInRelease);
        assert_eq!(demo_mode(false, true), DemoMode::Off);
        assert_eq!(demo_mode(false, false), DemoMode::Off);
    }

    #[test]
    fn dummy_delay_uses_valid_values() {
        assert_eq!(dummy_delay(Some("0")), Duration::ZERO);
        assert_eq!(dummy_delay(Some(" 5000 ")), Duration::from_millis(5_000));
    }

    #[test]
    fn dummy_delay_falls_back_to_default() {
        assert_eq!(dummy_delay(None), DEFAULT_DUMMY_DELAY);
        assert_eq!(dummy_delay(Some("")), DEFAULT_DUMMY_DELAY);
        assert_eq!(dummy_delay(Some("fast")), DEFAULT_DUMMY_DELAY);
        assert_eq!(dummy_delay(Some("-1")), DEFAULT_DUMMY_DELAY);
        assert_eq!(dummy_delay(Some("60001")), DEFAULT_DUMMY_DELAY);
    }

    #[test]
    fn proofread_returns_the_result_when_not_cancelled() {
        let cancelled = AtomicBool::new(false);
        let output = proofread_cancellable("こんにちわ", Duration::ZERO, &cancelled);
        assert_eq!(output.as_deref(), Some("こんにちは"));
    }

    #[test]
    fn proofread_stops_early_when_cancelled() {
        let cancelled = AtomicBool::new(true);
        let started = Instant::now();
        let output = proofread_cancellable("こんにちわ", Duration::from_secs(30), &cancelled);
        assert_eq!(output, None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
