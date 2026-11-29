//! 流れのうち、2つのローマ字の段階と段階1 を通す部分（全文ローマ字 → 判定役 → 段階1 → romaji 段階）と、
//! 段階2 から守る範囲（ローマ字の段階が直した所）を求める部分。`pipeline` から使う。
//!
//! 判定役（`romaji_full::judge`）は、段階2 のモデルが採点できるとき（採点を渡したとき。読み込みのときに romaji 段階が
//! オンで、採点のコンテキストを作って温められたとき）だけ、全文ローマ字の段階の直後に通す（Python の `romaji_full_eval run --judge` と同じく、段階1 は判定の後の文を受け取る）。

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_core::Span;

use crate::error::ProofreadError;
use crate::romaji::{run_romaji, RomajiOutput, RomajiSettings, ROMAJI_THRESHOLD};
use crate::romaji_full::{
    judge_output, run_romaji_full_with, LineScorer, RomajiFullError, RomajiFullOutput, UserWordTables,
    DEFAULT_THRESHOLD,
};
use crate::span_map::{map_spans, Replacement};
use crate::split_kanji::{run_split_kanji, KanjiReadingIndex, SplitKanjiOutput};
use crate::stage1::{run_stage1_locked, Analyzer, KanaKanjiModel, Stage1Output, Stage1Settings};
use crate::Timings;

/// 段階2 のモデルの採点と、1字ずつに割れた漢字を直す処理の読みの索引（どちらも、なければ `None`）。
#[derive(Default)]
pub(crate) struct Scoring<'a> {
    /// 判定役と、1字ずつに割れた漢字を直す処理が使う
    pub scorer: Option<&'a mut dyn LineScorer>,
    pub split_index: Option<&'a KanjiReadingIndex>,
}

/// 2つのローマ字の段階の設定と、全文ローマ字の段階に渡す利用者の語。
#[derive(Clone, Copy, Default)]
pub struct RomajiInputs<'u> {
    pub settings: RomajiSettings,
    /// 全文ローマ字の段階の利用者の語（`None` なら語なし）
    pub user_words: Option<&'u UserWordTables>,
}

/// 段階1 までの結果。
pub(crate) struct FirstStages {
    pub stage1: Stage1Output,
    /// 全文ローマ字の段階の出力（判定役を通したときは判定の後。通さなかった・失敗して飛ばしたときは `None`）
    pub full: Option<RomajiFullOutput>,
    /// `full` の文の中で、直した並びの範囲（段階2 から守る。判定役が戻した並びは含まない）
    pub full_windows: Vec<Span>,
    /// 全文ローマ字の段階が失敗して飛ばしたときの、エラーの説明
    pub full_error: Option<String>,
    /// 判定役が（取り消しのほかで）失敗して、判定せずに fixer の出力を使ったか
    pub judge_failed: bool,
    /// romaji 段階の出力（通さなかったときは `None`）
    pub fixed: Option<RomajiOutput>,
    /// 1字ずつに割れた漢字を直す処理の結果（置き換えは `stage1.edits` にも入る）
    pub split_kanji: SplitKanjiOutput,
    pub timings: Timings,
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// 全文ローマ字の段階（と判定役）の結果。
#[derive(Default)]
struct FullStage {
    output: Option<RomajiFullOutput>,
    windows: Vec<Span>,
    error: Option<String>,
    judge_failed: bool,
}

/// 全文ローマ字の段階を通す。取り消しのほかの失敗は、段階を飛ばして（文をそのまま渡して）先へ進む。
/// `scorer` があれば判定役も通す（採点の失敗は判定役の中で「点数なし」になり、変換は残る）。
fn full_stage<M: KanaKanjiModel, A: Analyzer>(
    zenz: &mut M,
    analyzer: &A,
    text: &str,
    inputs: (Option<&UserWordTables>, Option<&mut dyn LineScorer>),
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<FullStage, ProofreadError> {
    let (user, scorer) = inputs;
    let started = Instant::now();
    let found = run_romaji_full_with(zenz, analyzer, text, DEFAULT_THRESHOLD, cancel, user);
    timings.romaji_full_ms = Some(elapsed_ms(started));
    let fixed = match found {
        Ok(output) => output,
        Err(RomajiFullError::Cancelled) => return Err(ProofreadError::Cancelled),
        Err(error) => {
            return Ok(FullStage {
                error: Some(error.to_string()),
                ..FullStage::default()
            })
        }
    };
    match scorer {
        Some(scorer) => judge_stage(text, fixed, scorer, cancel, timings),
        None => Ok(unjudged(fixed, false)),
    }
}

/// 判定役を通さない（通せなかった）ときの結果。直した並びの範囲は fixer の記録から求める。
/// `judge_failed` は判定役が失敗したか（全文ローマ字の段階の失敗 `error` とは分ける）。
fn unjudged(fixed: RomajiFullOutput, judge_failed: bool) -> FullStage {
    let windows = fixed.output_windows();
    FullStage {
        output: Some(fixed),
        windows,
        error: None,
        judge_failed,
    }
}

/// fixer の出力に判定役を通す。取り消しのほかは失敗しない（採点の失敗は判定役の中で「点数なし」）。
/// ほかの失敗が起きたら、判定せずに fixer の出力を使い、`judge_failed` を立てる（全文ローマ字の段階の失敗にはしない）。
fn judge_stage(
    text: &str,
    fixed: RomajiFullOutput,
    scorer: &mut dyn LineScorer,
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<FullStage, ProofreadError> {
    let started = Instant::now();
    let judged = match judge_output(text, &fixed, scorer, cancel) {
        Ok(judged) => judged,
        Err(RomajiFullError::Cancelled) => return Err(ProofreadError::Cancelled),
        Err(_error) => return Ok(unjudged(fixed, true)),
    };
    // 判定しなかった（長すぎる文・記録が合わない・並びがない）ときは時間を残さない（ログの judge_ms が `-`）
    timings.romaji_judge_ms = judged.judged().then(|| elapsed_ms(started));
    Ok(FullStage {
        output: Some(judged.output),
        windows: judged.windows,
        error: None,
        judge_failed: false,
    })
}

/// 全文ローマ字の段階（→ 判定役）→ 段階1（1字ずつに割れた漢字を直す処理 → ほかの確認）→ romaji 段階の順に通し、
/// それぞれの時間を測る。2つのローマ字の段階は、設定でオンのときだけ通す（オフなら段階1 は入力をそのまま受け取る）。
/// 全文ローマ字の段階を先にするのは、段階1 と後の段階が、ローマ字のままでなく日本語を受け取るため。
/// 判定役は `scoring.scorer`（段階2 のモデルの採点）があるときだけ通す。1字ずつに割れた漢字を直す処理は、
/// 採点と読みの索引の両方があるときだけ通す（`timings.split_kanji_ms`。`stage1_ms` には含めない）。
pub(crate) fn first_stages<M: KanaKanjiModel, A: Analyzer>(
    zenz: &mut M,
    analyzer: &A,
    text: &str,
    settings: &Stage1Settings,
    romaji: RomajiInputs,
    scoring: Scoring,
    cancel: &AtomicBool,
) -> Result<FirstStages, ProofreadError> {
    let Scoring {
        mut scorer,
        split_index,
    } = scoring;
    let mut timings = Timings::default();
    let full = if romaji.settings.enabled {
        let inputs = (romaji.user_words, reborrow(&mut scorer));
        full_stage(zenz, analyzer, text, inputs, cancel, &mut timings)?
    } else {
        FullStage::default()
    };
    let FullStage {
        output: full,
        windows: full_windows,
        error: full_error,
        judge_failed,
    } = full;
    let stage1_input = full.as_ref().map_or(text, |f| f.text.as_str());
    let inputs = (scorer, split_index);
    let (split_kanji, stage1) = stage1_step(zenz, analyzer, stage1_input, settings, inputs, cancel, &mut timings)?;
    let fixed = if romaji.settings.enabled {
        let started = Instant::now();
        let fixed = run_romaji(zenz, analyzer, &stage1.text, ROMAJI_THRESHOLD, cancel)?;
        timings.romaji_ms = Some(elapsed_ms(started));
        Some(fixed)
    } else {
        None
    };
    Ok(FirstStages {
        stage1,
        full,
        full_windows,
        full_error,
        judge_failed,
        fixed,
        split_kanji,
        timings,
    })
}

/// 段階1: 1字ずつに割れた漢字を直す処理（`split_kanji_step`）→ ほかの確認（その置き換えを動かさない）。
/// 時間は `split_kanji_ms` と `stage1_ms` に分けて入れる。
fn stage1_step<M: KanaKanjiModel, A: Analyzer>(
    zenz: &mut M,
    analyzer: &A,
    text: &str,
    settings: &Stage1Settings,
    inputs: (Option<&mut dyn LineScorer>, Option<&KanjiReadingIndex>),
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<(SplitKanjiOutput, Stage1Output), ProofreadError> {
    let split_kanji = split_kanji_step(zenz, analyzer, text, inputs, cancel, timings)?;
    let started = Instant::now();
    let locked = split_kanji.edits.clone();
    let stage1 = run_stage1_locked(zenz, analyzer, text, settings, locked, cancel)?;
    timings.stage1_ms = elapsed_ms(started);
    Ok((split_kanji, stage1))
}

/// 採点を、もう一度使えるように短い間だけ借りる。
fn reborrow<'s>(scorer: &'s mut Option<&mut dyn LineScorer>) -> Option<&'s mut dyn LineScorer> {
    match scorer {
        Some(scorer) => Some(&mut **scorer),
        None => None,
    }
}

/// 1字ずつに割れた漢字を直す処理（段階1 の最初）。採点か読みの索引がなければ通さない（`unavailable`）。
fn split_kanji_step<M: KanaKanjiModel, A: Analyzer>(
    zenz: &mut M,
    analyzer: &A,
    text: &str,
    inputs: (Option<&mut dyn LineScorer>, Option<&KanjiReadingIndex>),
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<SplitKanjiOutput, ProofreadError> {
    let (Some(scorer), Some(index)) = inputs else {
        return Ok(SplitKanjiOutput::unavailable());
    };
    let started = Instant::now();
    let output = run_split_kanji(zenz, analyzer, index, scorer, text, cancel)?;
    timings.split_kanji_ms = Some(elapsed_ms(started));
    Ok(output)
}

/// 段階2 から守る範囲（位置は段階2 に渡した文の文字の番号）: romaji 段階が直した窓と、全文ローマ字の段階が
/// 直した並び（段階1 と romaji 段階の置き換えの分だけ位置を移したもの）。
pub(crate) fn protected_windows(first: &FirstStages) -> Vec<Span> {
    let mut windows = first
        .fixed
        .as_ref()
        .map(RomajiOutput::output_windows)
        .unwrap_or_default();
    if first.full.is_none() {
        return windows;
    }
    let stage1: Vec<Replacement> = first
        .stage1
        .edits
        .iter()
        .map(|e| Replacement {
            start: e.start,
            end: e.end,
            after_chars: e.after.chars().count(),
        })
        .collect();
    let mut runs = map_spans(&first.full_windows, &stage1);
    if let Some(fixed) = &first.fixed {
        let romaji: Vec<Replacement> = fixed
            .edits
            .iter()
            .map(|e| Replacement {
                start: e.start,
                end: e.end,
                after_chars: e.after.chars().count(),
            })
            .collect();
        runs = map_spans(&runs, &romaji);
    }
    windows.extend(runs);
    windows
}
