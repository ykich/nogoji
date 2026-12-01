//! Serving one job on the worker thread: strength, the models (or the demo
//! transform), and what is logged (counts and timings, never text).

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_model::kana_style::{KanaStyleOutput, KanaStyleSettings};
use nogoji_model::score_gate::ScoreGateStats;
use nogoji_model::split_kanji::SplitKanjiStats;
use nogoji_model::{ProofreadError, ProofreadResult, Proofreader, SkipReason};

use super::{Backend, Engine, Job, JobError, JobEvent, Proofread, MESSAGE_FAILED};
use crate::diffview::{Unproofread, UnproofreadReason};
use crate::engine_state::{self, JobPlan};
use crate::intent_fix_log::intent_fix_fields;
use crate::log;
use crate::romaji_log;
use crate::strength::Strength;
use crate::transform::{self, char_count};

const MESSAGE_READING: &str =
    "文章を解析できませんでした。文章が長すぎる可能性があります（目安は 16,000 字まで）。";

/// The lines logged when a job panicked: the kind, and the number of user
/// words in use (never the words), so a crash can be tied to the word list.
fn panic_lines(user_words: Option<usize>) -> Vec<String> {
    let mut lines = vec!["model failed: kind=panic".to_owned()];
    if let Some(count) = user_words {
        lines.push(format!("user_words entries={count}"));
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Served {
    Done,
    Panicked,
}

pub(super) fn serve(state: &Engine, backend: Option<&mut Backend>, job: Job) -> Served {
    let Job {
        text,
        cancel,
        reply,
    } = job;
    if cancel.load(Ordering::Relaxed) {
        // The flow is gone already; nobody is waiting for an answer.
        return Served::Done;
    }
    let Some(backend) = backend else {
        let message = match engine_state::plan_job(&state.status()) {
            JobPlan::Unavailable(message) => message,
            _ => MESSAGE_FAILED.to_owned(),
        };
        reply(JobEvent::Finished(Err(JobError::Unavailable(message))));
        return Served::Done;
    };
    reply(JobEvent::Started);
    state.set_busy(true);
    let strength = state.strength();
    let kana_style = state.kana_style();
    let user_words = match backend {
        Backend::Model(proofreader) => Some(proofreader.user_word_count()),
        Backend::Demo(_) => None,
    };
    let caught = panic::catch_unwind(AssertUnwindSafe(|| {
        run(backend, &text, &cancel, strength, kana_style)
    }));
    state.set_busy(false);
    let (result, served) = match caught {
        Ok(result) => (result, Served::Done),
        Err(_panic) => {
            for line in panic_lines(user_words) {
                log::line(&line);
            }
            (
                Err(JobError::Failed(engine_state::MESSAGE_BROKEN)),
                Served::Panicked,
            )
        }
    };
    if !reply(JobEvent::Finished(result)) {
        log::line("engine: result dropped, the flow already ended");
    }
    served
}

/// The one place where 修正の強さ reaches the models: stage 1's threshold,
/// changed without reloading (from the next proofread). On an error the
/// previous setting stays and only the kind of error is logged.
fn apply_strength(backend: &mut Backend, strength: Strength) {
    let Backend::Model(proofreader) = backend else {
        return;
    };
    let wanted = match strength.stage1_settings() {
        Ok(settings) => settings,
        Err(_invalid) => {
            log::line(&format!(
                "strength {}: invalid stage-1 settings; keeping the previous ones",
                strength.as_str()
            ));
            return;
        }
    };
    if proofreader.stage1_settings() != wanted {
        proofreader.set_stage1_settings(wanted);
        log::line(&format!(
            "strength {} applied: stage-1 threshold {}",
            strength.as_str(),
            wanted.threshold()
        ));
    }
}

/// 「ひらがなで書くのがふつうの語を、ひらがなにする」, changed without
/// reloading (from the next proofread). It does not depend on the strength.
fn apply_kana_style(backend: &mut Backend, enabled: bool) {
    let Backend::Model(proofreader) = backend else {
        return;
    };
    let wanted = KanaStyleSettings { enabled };
    if proofreader.kana_style_settings() != wanted {
        proofreader.set_kana_style_settings(wanted);
        log::line(&format!("kana_style applied: {enabled}"));
    }
}

/// Proofreads `text` with `strength` and the kana-style option applied
/// first; the result records that strength (so a feedback record names the
/// one actually used).
pub(super) fn run(
    backend: &mut Backend,
    text: &str,
    cancel: &AtomicBool,
    strength: Strength,
    kana_style: bool,
) -> Result<Proofread, JobError> {
    apply_strength(backend, strength);
    apply_kana_style(backend, kana_style);
    match backend {
        Backend::Demo(delay) => transform::proofread_cancellable(text, *delay, cancel)
            .map(|text| Proofread {
                stage1: text.clone(),
                text,
                strength,
                romaji: None,
                unproofread: Vec::new(),
            })
            .ok_or(JobError::Cancelled),
        Backend::Model(proofreader) => run_model(proofreader, text, cancel, strength),
    }
}

/// Stage 1, then stage 2 and the filter, unless loaded stage-1-only.
fn run_model(
    proofreader: &mut Proofreader,
    text: &str,
    cancel: &AtomicBool,
    strength: Strength,
) -> Result<Proofread, JobError> {
    let result = proofreader.proofread(text, cancel).map_err(job_error)?;
    let unproofread: Vec<Unproofread> = result
        .unproofread_lines()
        .iter()
        .map(|skipped| Unproofread {
            line: skipped.line,
            reason: match skipped.reason {
                SkipReason::TooLong => UnproofreadReason::TooLong,
                SkipReason::EmptyOutput => UnproofreadReason::EmptyOutput,
            },
        })
        .collect();
    log_result(text, &result, unproofread.len());
    Ok(Proofread {
        romaji: result.romaji.as_ref().map(|romaji| romaji.text.clone()),
        text: result.final_text,
        stage1: result.stage1.text,
        strength,
        unproofread,
    })
}

/// The stage-2 score gate (nogoji-model `score_gate`, Rust only): its time
/// and line counts, never text. `score_gate_ms=-` and zero counts when it did
/// not run (no stage 2, or no scoring context: see `romaji judge disabled`).
fn score_gate_fields(stats: Option<ScoreGateStats>, ms: Option<f64>) -> String {
    let ms = ms.map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    let stats = stats.unwrap_or_default();
    format!(
        "score_gate_ms={ms} gate_lines_scored={} gate_lines_unscored={} gate_failed={} gate_lines_reverted={}",
        stats.scored_lines, stats.unscored_lines, stats.failed_scores, stats.reverted_lines,
    )
}

/// The first stage-1 pass (nogoji-model `split_kanji`, Rust only): its time
/// and counts, never text. `split_kanji_ms=-` with `sk_unavailable=1` when it
/// did not run (no stage-2 scorer or no reading index).
fn split_kanji_fields(stats: &SplitKanjiStats, ms: Option<f64>) -> String {
    let ms = ms.map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    format!(
        "split_kanji_ms={ms} sk_unavailable={} sk_spans={} sk_skipped={} sk_no_readings={} sk_conversions={} sk_candidates={} sk_replaced={} sk_unjudged={} sk_unscorable_lines={} sk_unscorable_candidates={} sk_overflows={} sk_failed={} sk_search_capped={} sk_capped_readings={} sk_score_calls={} sk_prompt_failures={} sk_scoring_stopped={} sk_budget_exhausted={}",
        stats.unavailable,
        stats.spans,
        stats.skipped_spans,
        stats.spans_without_readings,
        stats.conversions,
        stats.candidates,
        stats.replaced,
        stats.unjudged_spans,
        stats.unscorable_lines,
        stats.unscorable_candidates,
        stats.conversion_overflows,
        stats.failed_scores,
        stats.reading_search_capped,
        stats.capped_readings,
        stats.score_calls,
        stats.prompt_failures,
        stats.scoring_stopped,
        stats.reading_budget_exhausted,
    )
}

/// The last step (nogoji-model `kana_style`, Rust only): its time and the
/// number of words rewritten, never the words. `kana_style_ms=-` when it did
/// not run (turned off in the settings).
fn kana_style_fields(output: Option<&KanaStyleOutput>, ms: Option<f64>) -> String {
    let ms = ms.map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    let (edits, failed) = output.map_or((0, false), |output| (output.edits.len(), output.failed));
    format!("kana_style_ms={ms} kana_style_edits={edits} kana_style_failed={failed}")
}

/// Counts and timings only, never text. `total_ms` is measured from start to
/// end of the proofread call, not summed from the parts.
fn log_result(text: &str, result: &ProofreadResult, unproofread_lines: usize) {
    let timings = result.timings;
    let romaji_ms = timings
        .romaji_ms
        .map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0}"));
    let (romaji_edits, romaji_skipped) = result
        .romaji
        .as_ref()
        .map_or((0, 0), |romaji| (romaji.edits.len(), romaji.skipped_spans));
    log::line(&format!(
        "model in_chars={} out_chars={} stage2_ran={} stage1_ms={:.0} {} romaji_ms={romaji_ms} romaji_edits={romaji_edits} romaji_skipped_spans={romaji_skipped} stage2_ms={:.0} filter_ms={:.0} {} {} {} total_ms={:.0} unproofread_lines={unproofread_lines} {}",
        char_count(text),
        char_count(&result.final_text),
        result.stage2_ran(),
        timings.stage1_ms,
        split_kanji_fields(&result.split_kanji.stats, timings.split_kanji_ms),
        timings.stage2_ms,
        timings.filter_ms,
        score_gate_fields(result.score_gate, timings.score_gate_ms),
        intent_fix_fields(result.intent_fix.as_ref(), timings.intent_fix_ms),
        kana_style_fields(result.kana_style.as_ref(), timings.kana_style_ms),
        timings.total_ms,
        romaji_log::romaji_full_fields(result),
    ));
}

/// Logs only the kind: the error texts of the libraries are not checked
/// to be free of input text.
fn job_error(error: ProofreadError) -> JobError {
    let (kind, message) = match error {
        ProofreadError::Cancelled => return JobError::Cancelled,
        ProofreadError::Reading(_) => ("reading", MESSAGE_READING),
        ProofreadError::Model(_) => ("model", MESSAGE_FAILED),
        ProofreadError::Edit(_) => ("edit", MESSAGE_FAILED),
        ProofreadError::Filter(_) => ("filter", MESSAGE_FAILED),
        ProofreadError::Stage2Disabled => ("stage2-disabled", MESSAGE_FAILED),
    };
    log::line(&format!("model failed: kind={kind}"));
    JobError::Failed(message)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nogoji_core::KanaEdit;
    use nogoji_model::kana_style::KanaStyleOutput;

    use super::*;

    #[test]
    fn the_score_gate_logs_counts_and_time_only() {
        let stats = ScoreGateStats {
            scored_lines: 3,
            reverted_lines: 1,
            unscored_lines: 2,
            failed_scores: 1,
            score_calls: 6,
        };
        assert_eq!(
            score_gate_fields(Some(stats), Some(12.4)),
            "score_gate_ms=12 gate_lines_scored=3 gate_lines_unscored=2 gate_failed=1 gate_lines_reverted=1"
        );
        assert_eq!(
            score_gate_fields(None, None),
            "score_gate_ms=- gate_lines_scored=0 gate_lines_unscored=0 gate_failed=0 gate_lines_reverted=0"
        );
    }

    #[test]
    fn the_split_kanji_pass_logs_counts_and_time_only() {
        let stats = SplitKanjiStats {
            spans: 3,
            skipped_spans: 1,
            spans_without_readings: 1,
            conversions: 9,
            candidates: 4,
            replaced: 1,
            unjudged_spans: 1,
            unscorable_lines: 1,
            failed_scores: 2,
            score_calls: 6,
            ..SplitKanjiStats::default()
        };
        assert_eq!(
            split_kanji_fields(&stats, Some(41.6)),
            "split_kanji_ms=42 sk_unavailable=0 sk_spans=3 sk_skipped=1 sk_no_readings=1 sk_conversions=9 sk_candidates=4 sk_replaced=1 sk_unjudged=1 sk_unscorable_lines=1 sk_unscorable_candidates=0 sk_overflows=0 sk_failed=2 sk_search_capped=0 sk_capped_readings=0 sk_score_calls=6 sk_prompt_failures=0 sk_scoring_stopped=0 sk_budget_exhausted=0"
        );
        // Not run (no stage-2 scorer or no reading index).
        let unavailable = SplitKanjiStats {
            unavailable: 1,
            ..SplitKanjiStats::default()
        };
        assert!(split_kanji_fields(&unavailable, None)
            .starts_with("split_kanji_ms=- sk_unavailable=1 sk_spans=0"));
    }

    #[test]
    fn the_kana_style_step_logs_counts_and_time_only() {
        let edit = KanaEdit {
            start: 0,
            end: 2,
            before: "殆ど".to_owned(),
            after: "ほとんど".to_owned(),
        };
        let output = KanaStyleOutput {
            edits: vec![edit.clone(), edit],
            failed: false,
        };
        let fields = kana_style_fields(Some(&output), Some(0.4));
        assert_eq!(
            fields,
            "kana_style_ms=0 kana_style_edits=2 kana_style_failed=false"
        );
        assert!(!fields.contains("殆ど") && !fields.contains("ほとんど"));
        let failed = KanaStyleOutput {
            edits: Vec::new(),
            failed: true,
        };
        assert_eq!(
            kana_style_fields(Some(&failed), Some(1.6)),
            "kana_style_ms=2 kana_style_edits=0 kana_style_failed=true"
        );
        // Turned off in the settings: not run at all.
        assert_eq!(
            kana_style_fields(None, None),
            "kana_style_ms=- kana_style_edits=0 kana_style_failed=false"
        );
    }

    #[test]
    fn a_panic_logs_the_number_of_user_words_only() {
        assert_eq!(
            panic_lines(Some(3)),
            ["model failed: kind=panic", "user_words entries=3"]
        );
        assert_eq!(panic_lines(None), ["model failed: kind=panic"]);
    }

    /// The strength a job ran with is what its result (and so its feedback
    /// record) carries; there is no placeholder to forget to overwrite.
    #[test]
    fn the_result_carries_the_strength_the_job_ran_with() {
        let never = AtomicBool::new(false);
        let mut backend = Backend::Demo(Duration::ZERO);
        for strength in [Strength::Strong, Strength::Conservative] {
            let Ok(result) = run(&mut backend, "いtも", &never, strength, true) else {
                panic!("demo proofread failed");
            };
            assert_eq!(result.strength, strength);
            assert_eq!(result.text, "いつも");
        }
    }
}
