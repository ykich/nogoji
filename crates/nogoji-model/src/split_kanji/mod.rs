//! 段階1 の最初: 仮名漢字変換が語の読みを区切って変換し、関係のない1字の漢字が並んだ所（例: じゅ|う|ぶん → 樹宇文。
//! 正しくは 十分）を直す。**Python の本番の処理に対応するものはない（Rust だけ）**。決まりは Python の試作
//! （`sk-probe`。`detect(sub="run")`・`collect.joined_readings`・`timing.py` の順）と同じ。
//!
//! 1. 確かめる並び（`detect`）: 漢字が続くかぎり取った 2〜8 字の並びで、Sudachi が2つ以上の形態素に割り、どれかが1字の
//!    もの（または辞書にない語を含むもの）。並び全体を1つとして確かめる
//! 2. 読み（`readings`）: 字ごとの漢字1字の語の読みをつなぎ、漢字2字以上の語1つか2つの読みになるものを、
//!    (種類, −重み, 読み) の順に上から `MAX_SPLIT_KANJI_READINGS` 個
//! 3. 変換: 読みごとに zenz の貪欲法で、文の中で変換する（プロンプトは段階1 の再変換と同じ `build_prompt`）。
//!    出力が漢字だけで、元の並びと違い、Sudachi で `MAX_CANDIDATE_WORDS` 語以下・辞書にない語なしのものを候補にする
//! 4. 判定: 段階2 のモデルの採点（`LineScorer`）で、上げ幅 = 点数（候補を当てた行）− 点数（元の行）。
//!    並びごとにいちばん上げ幅の大きい候補を、上げ幅が `MIN_SPLIT_KANJI_GAIN` 以上なら当てる。
//!    候補は1つずつ元の行に当てて採点する（ほかの並びの置き換えは重ねない）。重ならない並びは、1つの行でいくつでも直す
//!
//! 行（段階2 に送る単位）の元の点数を先に測り、測れない行（長すぎる・空・採点の失敗）の並びは変換しない。
//! 取り消しは並びごとと採点の前ごとに確かめる（貪欲法の中でも、一歩ごとに確かめる）。
//!
//! 限界: 正しい語の読みが候補に入らないとき（読みの上限で切れた・字の読みが辞書にない）、もっともらしいが違う語に
//! 書き換えることがある（採点は、意味の通らない並びより、どの語でも自然と見るため）。

pub mod detect;
pub mod index;
mod output;
pub mod readings;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

pub use detect::{split_kanji_spans, MAX_RUN_CHARS, MIN_RUN_CHARS};
pub use index::{IndexError, IndexFailure, KanjiReadingIndex, KanjiReadingIndexBuilder, SplitKanjiIndexStatus};
use nogoji_core::{apply_edits, is_kanji, Edit, Span};
pub use output::{SplitKanjiOutput, SplitKanjiStats};
pub use readings::{
    span_readings, span_readings_limited, JoinedReading, ReadingKind, SpanReadings, MAX_CHAR_READING_KANA,
    MAX_READING_SEARCH_STEPS,
};

use crate::error::{ModelError, ProofreadError};
use crate::romaji_full::LineScorer;
use crate::score_gate::{sent_lines, Line};
use crate::stage1::{check_cancel, Analyzer, KanaKanjiModel, Stage1Edit};
use crate::zenz_text::{build_prompt, round4, to_katakana};

/// 置き換える上げ幅（行の対数確率の合計の差）の下限。ちょうど 16.0 は置き換える（利用者が決めた値）
pub const MIN_SPLIT_KANJI_GAIN: f64 = 16.0;
/// 1回の校閲で確かめる並びの上限（先頭から）。超えた分は直さず `SplitKanjiStats::skipped_spans` に数える
pub const MAX_SPLIT_KANJI_SPANS: usize = 32;
/// 並び1つで変換する読みの上限（並べた順の上から）
pub const MAX_SPLIT_KANJI_READINGS: usize = 8;
/// 候補の出力を Sudachi で分けたときの語の数の上限
pub const MAX_CANDIDATE_WORDS: usize = 2;
/// 貪欲法で出すトークンの上限 = 読みの字数 × これ + `GREEDY_TOKEN_MARGIN`（試作の `FastZenz.greedy` と同じ）
const GREEDY_TOKENS_PER_KANA: usize = 2;
const GREEDY_TOKEN_MARGIN: usize = 8;
/// 1回の校閲で、読みを探すときに試す選び方の数の合計の上限（並び1つの上限 `readings::MAX_READING_SEARCH_STEPS` の 5 つ分）。
/// 超えたら、残りの並びは読みを探さない（`SplitKanjiStats::reading_budget_exhausted`）
pub const MAX_RUN_READING_SEARCH_STEPS: usize = 1_000_000;
/// 想定外の採点の失敗がこの回数続いたら、その回の残りの採点をやめる（モデルが壊れているときに呼び続けない）
pub const MAX_CONSECUTIVE_SCORE_FAILURES: usize = 2;

/// 行の点数を測った結果。
enum Scored {
    Value(f64),
    /// 長すぎる・空の行
    Unscorable,
    /// 想定外の失敗・有限でない点数
    Failed,
    /// 失敗が続いて採点をやめた後（採点を呼ばない）
    Stopped,
}

/// 変換する並び1つと、変換する読み（平仮名。上から `MAX_SPLIT_KANJI_READINGS` 個）。
struct Prepared {
    span: Span,
    readings: Vec<String>,
}

struct Pass<'a, M, A> {
    model: &'a mut M,
    analyzer: &'a A,
    index: &'a KanjiReadingIndex,
    scorer: &'a mut dyn LineScorer,
    cancel: &'a AtomicBool,
    chars: Vec<char>,
    stats: SplitKanjiStats,
    /// 続いている想定外の採点の失敗の数
    failures_in_a_row: usize,
}

/// 1字ずつに割れた漢字の並びを直す（モジュールの説明の 1〜4）。`text` は段階1 の入力。
pub fn run_split_kanji<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    index: &KanjiReadingIndex,
    scorer: &mut dyn LineScorer,
    text: &str,
    cancel: &AtomicBool,
) -> Result<SplitKanjiOutput, ProofreadError> {
    let tokens = analyzer.tokenize_with_oov(text)?;
    let mut spans = split_kanji_spans(text, &tokens);
    let mut pass = Pass {
        model,
        analyzer,
        index,
        scorer,
        cancel,
        chars: text.chars().collect(),
        stats: SplitKanjiStats::default(),
        failures_in_a_row: 0,
    };
    pass.stats.skipped_spans = spans.len().saturating_sub(MAX_SPLIT_KANJI_SPANS);
    spans.truncate(MAX_SPLIT_KANJI_SPANS);
    pass.stats.spans = spans.len();
    let mut edits = Vec::new();
    for (line, members) in group_by_line(text, spans, &mut pass.stats) {
        edits.extend(pass.check_line(&line, &members)?);
    }
    Ok(SplitKanjiOutput {
        edits,
        stats: pass.stats,
    })
}

/// 並びを、入っている行（段階2 に送る行）ごとに分ける（行の順）。どの行にも入らない並びは `unjudged_spans` に数える。
fn group_by_line(text: &str, spans: Vec<Span>, stats: &mut SplitKanjiStats) -> Vec<(Line, Vec<Span>)> {
    let mut grouped: Vec<(Line, Vec<Span>)> = sent_lines(text).into_iter().map(|line| (line, Vec::new())).collect();
    for span in spans {
        match grouped
            .iter_mut()
            .find(|(line, _)| line.start <= span.start && span.end <= line.end)
        {
            Some((_, members)) => members.push(span),
            None => stats.unjudged_spans += 1,
        }
    }
    grouped.retain(|(_, members)| !members.is_empty());
    grouped
}

/// 変換の出力 `output` を、並び `surface` の置き換えの候補にするか（試作の `timing.py` の絞り込み）。
/// 漢字だけで、元の並びと違い、出力だけを形態素に分けて `MAX_CANDIDATE_WORDS` 語以下・辞書にない語なしのもの。
pub fn is_candidate_output<A: Analyzer>(analyzer: &A, output: &str, surface: &str) -> Result<bool, ProofreadError> {
    if output.is_empty() || !output.chars().all(is_kanji) || output == surface {
        return Ok(false);
    }
    let tokens = analyzer.tokenize_with_oov(output)?;
    Ok(tokens.len() <= MAX_CANDIDATE_WORDS && tokens.iter().all(|(_, unknown)| !unknown))
}

impl<M: KanaKanjiModel, A: Analyzer> Pass<'_, M, A> {
    fn slice(&self, span: Span) -> String {
        self.chars[span.start..span.end].iter().collect()
    }

    /// 行 `line` の並び `members` を確かめ、置き換えを返す。読みのある並びがなければ、行を採点しない。
    fn check_line(&mut self, line: &Line, members: &[Span]) -> Result<Vec<Stage1Edit>, ProofreadError> {
        check_cancel(self.cancel)?;
        if self.stats.scoring_stopped > 0 {
            // 採点をやめた後の行は、読みも求めない
            self.stats.unjudged_spans += members.len();
            return Ok(Vec::new());
        }
        let mut prepared = Vec::new();
        for &span in members {
            prepared.extend(self.prepare(span)?);
        }
        if prepared.is_empty() {
            return Ok(Vec::new());
        }
        let base = match self.score(&line.text)? {
            Scored::Value(value) => value,
            unscored => {
                // 採点をやめた後（`Stopped`）と想定外の失敗（`Failed`。`failed_scores` に数えた）は、行の数に入れない
                self.stats.unscorable_lines += usize::from(matches!(unscored, Scored::Unscorable));
                self.stats.unjudged_spans += prepared.len();
                return Ok(Vec::new());
            }
        };
        let mut edits = Vec::new();
        let total = prepared.len();
        for (done, item) in prepared.into_iter().enumerate() {
            check_cancel(self.cancel)?;
            if self.stats.scoring_stopped > 0 {
                // 前の並びで採点をやめた。残りの並びは変換しない
                self.stats.unjudged_spans += total - done;
                break;
            }
            let candidates = self.convert(&item)?;
            if let Some((after, gain)) = self.best_candidate(line, item.span, base, candidates)? {
                self.stats.replaced += 1;
                edits.push(Stage1Edit {
                    start: item.span.start,
                    end: item.span.end,
                    before: self.slice(item.span),
                    after,
                    margin: round4(gain),
                });
            }
        }
        Ok(edits)
    }

    /// 並びの読みを求める（上から `MAX_SPLIT_KANJI_READINGS` 個。同じ読みが2回入っていても、そのまま数える）。
    /// 読みがなければ `None`。
    /// 1回の校閲の合計の上限（`MAX_RUN_READING_SEARCH_STEPS`）の残りで探し、使い切っていたら探さない。
    fn prepare(&mut self, span: Span) -> Result<Option<Prepared>, ProofreadError> {
        let remaining = MAX_RUN_READING_SEARCH_STEPS.saturating_sub(self.stats.reading_search_steps);
        if remaining == 0 {
            self.stats.reading_budget_exhausted += 1;
            return Ok(None);
        }
        let limit = remaining.min(MAX_READING_SEARCH_STEPS);
        let found = span_readings_limited(self.index, &self.slice(span), limit, self.cancel)?;
        self.stats.reading_search_steps += found.steps;
        let cut_by_budget = found.search_capped && limit < MAX_READING_SEARCH_STEPS;
        self.stats.reading_budget_exhausted += usize::from(cut_by_budget);
        self.stats.reading_search_capped += usize::from(found.search_capped && !cut_by_budget);
        if found.readings.is_empty() {
            self.stats.spans_without_readings += 1;
            return Ok(None);
        }
        self.stats.capped_readings += found.readings.len().saturating_sub(MAX_SPLIT_KANJI_READINGS);
        let readings = found
            .readings
            .into_iter()
            .take(MAX_SPLIT_KANJI_READINGS)
            .map(|joined| joined.reading)
            .collect();
        Ok(Some(Prepared { span, readings }))
    }

    /// 行の点数（対数確率の合計）。採点の前に取り消しを確かめる。想定外の失敗は `failed_scores` に数え、
    /// `MAX_CONSECUTIVE_SCORE_FAILURES` 回続いたら、この回の残りは採点しない（`Stopped`。`scoring_stopped` を 1 にする）。
    fn score(&mut self, line: &str) -> Result<Scored, ProofreadError> {
        check_cancel(self.cancel)?;
        if self.stats.scoring_stopped > 0 {
            return Ok(Scored::Stopped);
        }
        self.stats.score_calls += 1;
        Ok(match self.scorer.score_line(line) {
            Ok(score) if score.log_prob.is_finite() => {
                self.failures_in_a_row = 0;
                Scored::Value(score.log_prob)
            }
            Err(ModelError::ContextOverflow { .. } | ModelError::EmptyPrompt) => Scored::Unscorable,
            Ok(_) | Err(_) => {
                self.stats.failed_scores += 1;
                self.failures_in_a_row += 1;
                if self.failures_in_a_row >= MAX_CONSECUTIVE_SCORE_FAILURES {
                    self.stats.scoring_stopped = 1;
                }
                Scored::Failed
            }
        })
    }

    /// 読みを1つずつ文の中で変換し、候補（重なりを除き、読みの順）を返す。同じ読みは1回だけ変換する。
    fn convert(&mut self, item: &Prepared) -> Result<Vec<String>, ProofreadError> {
        let surface = self.slice(item.span);
        // 左右の文脈は並びごとに1回だけ作る
        let left: String = self.chars[..item.span.start].iter().collect();
        let right: String = self.chars[item.span.end..].iter().collect();
        let mut converted: HashMap<&str, Option<String>> = HashMap::new();
        let mut candidates: Vec<String> = Vec::new();
        for reading in &item.readings {
            if !converted.contains_key(reading.as_str()) {
                let output = self.greedy(&left, &right, reading)?;
                converted.insert(reading, output);
            }
            let Some(output) = converted.get(reading.as_str()).cloned().flatten() else {
                continue;
            };
            if !candidates.contains(&output) && is_candidate_output(self.analyzer, &output, &surface)? {
                candidates.push(output);
            }
        }
        Ok(candidates)
    }

    /// 読み `reading`（平仮名）を、左右の文脈 `left` / `right` の間で貪欲法で変換する。プロンプトが長すぎるときは `None`。
    fn greedy(&mut self, left: &str, right: &str, reading: &str) -> Result<Option<String>, ProofreadError> {
        let reading = to_katakana(reading);
        let Some(prompt) = build_prompt(left, right, &reading) else {
            self.stats.prompt_failures += 1;
            return Ok(None);
        };
        let max_new_tokens = reading.chars().count() * GREEDY_TOKENS_PER_KANA + GREEDY_TOKEN_MARGIN;
        self.stats.conversions += 1;
        match self.model.greedy(&prompt, max_new_tokens, self.cancel) {
            Ok(Some(output)) => Ok(Some(output)),
            Ok(None) => Err(ProofreadError::Cancelled),
            Err(ModelError::ContextOverflow { .. }) => {
                self.stats.conversion_overflows += 1;
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// 候補を1つずつ元の行に当てて採点し、上げ幅がいちばん大きいもの（同じなら先のもの）を、
    /// 上げ幅が `MIN_SPLIT_KANJI_GAIN` 以上なら (候補, 上げ幅) で返す。
    fn best_candidate(
        &mut self,
        line: &Line,
        span: Span,
        base: f64,
        candidates: Vec<String>,
    ) -> Result<Option<(String, f64)>, ProofreadError> {
        let mut best: Option<(String, f64)> = None;
        for candidate in candidates {
            let edit = Edit::new(span.start - line.start, span.end - line.start, candidate.as_str());
            let replaced = apply_edits(&line.text, &[edit])?;
            self.stats.candidates += usize::from(self.stats.scoring_stopped == 0);
            let gain = match self.score(&replaced)? {
                Scored::Value(value) => value - base,
                Scored::Unscorable => {
                    self.stats.unscorable_candidates += 1;
                    continue;
                }
                Scored::Failed => continue,
                Scored::Stopped => break,
            };
            if best.as_ref().map_or(true, |(_, top)| gain > *top) {
                best = Some((candidate, gain));
            }
        }
        Ok(best.filter(|(_, gain)| *gain >= MIN_SPLIT_KANJI_GAIN))
    }
}
