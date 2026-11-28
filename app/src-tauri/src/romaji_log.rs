//! Log fields for the full-romaji stage and its judge: kinds, counts and
//! timings only, never text (the judge's error texts are not checked to be
//! free of input text, so only whether something failed is logged).

use nogoji_model::romaji_full::VerdictCounts;
use nogoji_model::{JudgeStatus, ProofreadResult};

/// The scoring context's state after loading, for the `models ready` line
/// (`romaji_judge=`). The context is made whenever stage 2 is loaded (also
/// with romaji off), because the stage-2 score gate uses it as well as the
/// judge, so `not-loaded` now means "no stage 2" only.
pub fn judge_status_name(status: JudgeStatus) -> &'static str {
    match status {
        JudgeStatus::NotLoaded => "not-loaded",
        JudgeStatus::Ready => "ready",
        JudgeStatus::Disabled(_) => "disabled",
    }
}

/// One line when the scoring context was turned off while loading (it could
/// not be made, or the warm-up scoring failed). This disables both the romaji
/// judge and the stage-2 score gate; stage 2 itself still works. Only the
/// kind is logged.
pub fn judge_disabled_line(status: JudgeStatus) -> Option<String> {
    match status {
        JudgeStatus::Disabled(kind) => Some(format!(
            "engine: romaji judge disabled kind={} score_gate=off",
            kind.as_str()
        )),
        JudgeStatus::NotLoaded | JudgeStatus::Ready => None,
    }
}

/// The full-romaji stage and its judge. The judge runs only with stage 2
/// loaded and romaji on, and only counts when it scored or
/// judged a run (`judge_ms=-` otherwise).
/// `romaji_full_failed` is the stage itself; `judge_failed` is the judge
/// alone (the fixer's output was used unjudged).
pub fn romaji_full_fields(result: &ProofreadResult) -> String {
    let full = result.romaji_full.as_ref();
    let runs = full.map_or(0, |full| full.converted_runs());
    let failed = result.romaji_full_error.is_some();
    let verdicts = full.map_or_else(VerdictCounts::default, |full| {
        VerdictCounts::of(&full.records)
    });
    let judge_ms = result
        .timings
        .romaji_judge_ms
        .map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    format!(
        "romaji_full_runs={runs} romaji_full_failed={failed} judge_failed={} judge_ms={judge_ms} judge_keep={} judge_veto={} judge_unscored={} judge_released={}",
        result.romaji_judge_failed,
        verdicts.keep,
        verdicts.veto,
        verdicts.unscored,
        verdicts.released,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nogoji_model::JudgeDisabled;

    #[test]
    fn only_a_disabled_judge_logs_a_line_with_its_kind() {
        assert_eq!(judge_disabled_line(JudgeStatus::Ready), None);
        assert_eq!(judge_disabled_line(JudgeStatus::NotLoaded), None);
        assert_eq!(
            judge_disabled_line(JudgeStatus::Disabled(JudgeDisabled::WarmUp)).as_deref(),
            Some("engine: romaji judge disabled kind=warm-up score_gate=off")
        );
        assert_eq!(
            judge_disabled_line(JudgeStatus::Disabled(JudgeDisabled::Context)).as_deref(),
            Some("engine: romaji judge disabled kind=context score_gate=off")
        );
        assert_eq!(
            judge_status_name(JudgeStatus::Disabled(JudgeDisabled::Context)),
            "disabled"
        );
    }
}
