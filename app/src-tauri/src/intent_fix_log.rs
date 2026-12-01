//! Log fields for the intent fix (nogoji-model `intent_fix`, Rust only): its
//! time, the number of fixes it applied and why it skipped the text or lines.
//! Kinds, counts and timings only, never text.

use nogoji_model::intent_fix::{IntentFixOutput, LineSkipReason};

/// Line-skip reasons in a fixed order, so the field reads the same each time.
const LINE_SKIP_REASONS: [LineSkipReason; 3] = [
    LineSkipReason::UnscorableLine,
    LineSkipReason::TooMany,
    LineSkipReason::AnalysisError,
];

/// `intent_fix_ms=-` and zero counts when it did not run (no stage 2, or no
/// scoring context). `intent_skipped` is the reason the whole text was
/// skipped (`-` if it was not), `intent_line_skips` the count of skipped lines
/// per reason (`-` if none), and `intent_failed` the unexpected scoring
/// failures.
pub fn intent_fix_fields(output: Option<&IntentFixOutput>, ms: Option<f64>) -> String {
    let ms = ms.map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    let Some(output) = output else {
        return format!("intent_fix_ms={ms} intent_fixes=0 intent_skipped=- intent_line_skips=- intent_failed=0");
    };
    let skipped = output.skipped.map_or("-", |reason| reason.as_str());
    let line_skips: Vec<String> = LINE_SKIP_REASONS
        .iter()
        .filter_map(|&reason| {
            let count = output
                .line_skips
                .iter()
                .filter(|skip| skip.reason == reason)
                .count();
            (count > 0).then(|| format!("{}:{count}", reason.as_str()))
        })
        .collect();
    let line_skips = if line_skips.is_empty() {
        "-".to_owned()
    } else {
        line_skips.join(",")
    };
    format!(
        "intent_fix_ms={ms} intent_fixes={} intent_skipped={skipped} intent_line_skips={line_skips} intent_failed={}",
        output.chosen.len(),
        output.failed_scores,
    )
}

#[cfg(test)]
mod tests {
    use nogoji_model::intent_fix::{IntentFixSkip, LineSkip};

    use super::*;

    #[test]
    fn the_intent_fix_logs_counts_kinds_and_time_only() {
        let skip = |line, reason| LineSkip { line, reason };
        let output = IntentFixOutput {
            chosen: vec![0, 3],
            line_skips: vec![
                skip(1, LineSkipReason::TooMany),
                skip(2, LineSkipReason::UnscorableLine),
                skip(4, LineSkipReason::TooMany),
            ],
            failed_scores: 1,
            ..IntentFixOutput::default()
        };
        assert_eq!(
            intent_fix_fields(Some(&output), Some(41.6)),
            "intent_fix_ms=42 intent_fixes=2 intent_skipped=- intent_line_skips=unscorable_line:1,too_many:2 intent_failed=1"
        );
        let skipped = IntentFixOutput {
            skipped: Some(IntentFixSkip::NotImplemented),
            ..IntentFixOutput::default()
        };
        assert_eq!(
            intent_fix_fields(Some(&skipped), Some(0.2)),
            "intent_fix_ms=0 intent_fixes=0 intent_skipped=not_implemented intent_line_skips=- intent_failed=0"
        );
        assert_eq!(
            intent_fix_fields(None, None),
            "intent_fix_ms=- intent_fixes=0 intent_skipped=- intent_line_skips=- intent_failed=0"
        );
    }
}
