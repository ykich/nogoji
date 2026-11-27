//! Timestamped logging to stdout.
//!
//! Privacy rule (carried over from spikes/textio): text content never reaches
//! the log. Log only timings, character counts, pasteboard type names and
//! sizes, bundle ids and outcomes. There is deliberately no helper that takes
//! a text body.

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

const MILLIS_PER_SECOND: u128 = 1_000;
const SECONDS_PER_MINUTE: u128 = 60;
const MINUTES_PER_HOUR: u128 = 60;
const HOURS_PER_DAY: u128 = 24;

/// Prints one log line prefixed with the UTC time of day. Never panics
/// (unlike `println!`): a panic mid-flow would skip later steps, and this is
/// also called while the clipboard is being restored during unwinding.
pub fn line(message: &str) {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let text = format!("[{}Z] {message}", format_time_of_day(millis));
    if writeln!(std::io::stdout().lock(), "{text}").is_ok() {
        return;
    }
    // stdout is gone (e.g. closed pipe): fall back to stderr. If that fails
    // too there is no channel left to report on, so the error is dropped.
    let _unreportable = writeln!(std::io::stderr().lock(), "{text}");
}

/// The one line logged for a panic: where and on which thread, never the
/// panic message (it can quote the user's text, e.g. a string-slicing error).
pub fn panic_line(location: Option<(&str, u32)>, thread: Option<&str>) -> String {
    let place = location.map_or_else(
        || "<unknown>".to_owned(),
        |(file, line)| format!("{file}:{line}"),
    );
    format!(
        "panic at {place} on thread {}",
        thread.unwrap_or("<unnamed>")
    )
}

/// Replaces the default panic hook, which prints the panic message (and so
/// possibly the user's text) to stderr, with [`panic_line`] into the log.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|location| (location.file(), location.line()));
        line(&panic_line(location, std::thread::current().name()));
    }));
}

/// Formats milliseconds since the Unix epoch as `HH:MM:SS.mmm` (UTC).
pub fn format_time_of_day(epoch_millis: u128) -> String {
    let millis = epoch_millis % MILLIS_PER_SECOND;
    let total_seconds = epoch_millis / MILLIS_PER_SECOND;
    let seconds = total_seconds % SECONDS_PER_MINUTE;
    let total_minutes = total_seconds / SECONDS_PER_MINUTE;
    let minutes = total_minutes % MINUTES_PER_HOUR;
    let hours = (total_minutes / MINUTES_PER_HOUR) % HOURS_PER_DAY;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_line_has_the_place_and_thread_only() {
        assert_eq!(
            panic_line(Some(("src/engine.rs", 42)), Some("nogoji-model")),
            "panic at src/engine.rs:42 on thread nogoji-model"
        );
        assert_eq!(
            panic_line(None, None),
            "panic at <unknown> on thread <unnamed>"
        );
    }

    #[test]
    fn formats_epoch_start() {
        assert_eq!(format_time_of_day(0), "00:00:00.000");
    }

    #[test]
    fn formats_time_within_a_day() {
        let millis = ((13 * 60 + 5) * 60 + 9) * 1_000 + 42;
        assert_eq!(format_time_of_day(millis), "13:05:09.042");
    }

    #[test]
    fn wraps_at_day_boundary() {
        let one_day = 24 * 60 * 60 * 1_000;
        assert_eq!(format_time_of_day(one_day + 1), "00:00:00.001");
    }
}
