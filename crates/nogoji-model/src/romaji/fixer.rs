//! モデルと形態素解析を使う部分。Python の `RomajiFixer`（check_text / check_span / _rank / _best）と同じ。

use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{apply_edits, Edit, Morpheme, Span};
use serde::Serialize;

use super::ordered::OrderedMap;
use super::select::{
    choose_edits, latin_letters, merge_converted, neighbours_of, restore_core_width, select_for_scoring, FormKey,
    Scope, SpanChoice, Truncated, MAX_PLAIN_SCORED, MAX_REVERTED_SCORED,
};
use super::spans::{find_latin_spans, is_romaji_word, to_ascii_letters};
use super::window::{
    gather_candidates, keeps_kana_parts, layouts_for, protected_kana, Candidate, DEFAULT_MAX_DISTANCE,
};
use crate::error::{ModelError, ProofreadError};
use crate::stage1::{Analyzer, KanaKanjiModel};
use crate::zenz_text::{build_prompt, LEFT_CONTEXT_TAG};

/// 採用する余裕の下限（dev で決めた m=6）
pub const ROMAJI_THRESHOLD: f64 = 6.0;
/// 読みに戻した候補のうち、仮名漢字変換まで進める数
pub const SHORTLIST: usize = 3;
pub const BEAM_WIDTH: usize = 4;
pub const MAX_NEW_TOKENS_MARGIN: usize = 4;
/// 記録に残す上位の表記の数
const KEPT_TOP: usize = 3;
/// 1つの文章で調べる英字の範囲の上限。これを超えた分は直さない（`RomajiOutput::skipped_spans` に数える）
pub const MAX_LATIN_SPANS: usize = 64;

/// 上位の表記1つ（調査用）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopForm {
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub lm: f64,
    pub cost: f64,
}

/// 英字の範囲1つを調べた結果（Python の候補ファイルの1件と同じ中身）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RomajiSpan {
    pub span: (usize, usize),
    pub latin: String,
    pub romaji_word: bool,
    pub layouts: usize,
    pub kana_candidates: usize,
    pub truncated_plain: bool,
    pub truncated_reverted: bool,
    pub shortlist: usize,
    pub forms: usize,
    pub converted_forms: usize,
    /// いちばん良い置き換え（余裕は小数点以下3桁）。候補がない・長すぎて飛ばしたときは `None`
    pub choice: Option<RomajiChoice>,
    pub original_lm: Option<f64>,
    pub top: Vec<TopForm>,
    /// 入力が長すぎてモデルに入らなかった
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RomajiChoice {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub cost: f64,
    pub margin: f64,
}

/// romaji 段階が直した1か所（位置は段階の入力の文字の番号）。
///
/// 範囲は窓全体（英字と、読みに戻した左右の語）で、最小の変更ではない。差分の表示は `nogoji_core::side_by_side` が最小にする。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RomajiEdit {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub margin: f64,
}

/// romaji 段階の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RomajiOutput {
    pub text: String,
    pub edits: Vec<RomajiEdit>,
    pub spans: Vec<RomajiSpan>,
    /// 範囲が多すぎて（`MAX_LATIN_SPANS` を超えて）調べずに見送った英字の範囲の数（後ろの範囲から見送る）
    pub skipped_spans: usize,
}

impl RomajiOutput {
    /// 直した窓の、出力の文（`text`）の中での範囲（位置の順）。`edits` の位置は入力の文のものなので、前の直しの長さの差だけずらす。
    pub fn output_windows(&self) -> Vec<Span> {
        let mut shift: isize = 0;
        let mut windows = Vec::with_capacity(self.edits.len());
        for edit in &self.edits {
            let start = edit.start.saturating_add_signed(shift);
            let after = edit.after.chars().count();
            windows.push(Span::new(start, start + after));
            shift += after as isize - (edit.end - edit.start) as isize;
        }
        windows
    }
}

/// 小数点以下3桁に丸める（Python の `round(x, 3)`）。
pub fn round3(value: f64) -> f64 {
    format!("{value:.3}").parse().unwrap_or(value)
}

fn cancelled(cancel: &AtomicBool) -> Result<(), ProofreadError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ProofreadError::Cancelled);
    }
    Ok(())
}

/// 左文脈として prefix + 続きを読んだときの、続きの対数確率（zenz を言語モデルとして使う）。
///
/// 全角の英字はモデルの語彙では細切れになり点数が不当に低くなるので、採点だけ半角にそろえる。
fn lm_scores<M: KanaKanjiModel>(
    model: &mut M,
    prefix: &str,
    continuations: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<f64>, ProofreadError> {
    let prompt = format!("{LEFT_CONTEXT_TAG}{}", to_ascii_letters(prefix));
    let outputs: Vec<String> = continuations.iter().map(|c| to_ascii_letters(c)).collect();
    let refs: Vec<&str> = outputs.iter().map(String::as_str).collect();
    model
        .score_outputs_cancellable(&prompt, &refs, cancel)?
        .ok_or(ProofreadError::Cancelled)
}

/// 候補の読みを、左右の文脈つきで zenz に変換させた表記。英字の部分が変わったもの、元が仮名の部分を変えたものは捨てる。
fn conversions<M: KanaKanjiModel>(
    model: &mut M,
    chars: &[char],
    candidate: &Candidate,
    cancel: &AtomicBool,
) -> Result<Vec<String>, ProofreadError> {
    if candidate.reading.is_empty() {
        return Ok(Vec::new());
    }
    let layout = &candidate.layout;
    let (head, tail) = protected_kana(candidate);
    let reading = to_ascii_letters(&candidate.reading);
    let left: String = chars[..layout.start].iter().collect();
    let right: String = chars[layout.end..].iter().collect();
    let Some(prompt) = build_prompt(&to_ascii_letters(&left), &to_ascii_letters(&right), &reading) else {
        return Ok(Vec::new());
    };
    let max_new_tokens = reading.chars().count() + MAX_NEW_TOKENS_MARGIN;
    let beams = model
        .beam_for_conversion(&prompt, BEAM_WIDTH, max_new_tokens, cancel)?
        .ok_or(ProofreadError::Cancelled)?;
    let wanted = latin_letters(&candidate.kana);
    Ok(beams
        .into_iter()
        .filter(|(surface, _)| !surface.is_empty())
        .map(|(surface, _)| restore_core_width(&surface, &layout.core))
        .filter(|surface| latin_letters(surface) == wanted && keeps_kana_parts(surface, &candidate.kana, &head, &tail))
        .collect())
}

type Forms = OrderedMap<FormKey, (Candidate, f64)>;

/// 費用を引いた点数の高い順（同点は入れた順）。
fn ranked(forms: &Forms) -> Vec<(f64, &FormKey, &Candidate, f64)> {
    let mut totals: Vec<(f64, &FormKey, &Candidate, f64)> = forms
        .iter()
        .map(|(key, (candidate, score))| (score - candidate.cost, key, candidate, *score))
        .collect();
    totals.sort_by(|a, b| b.0.total_cmp(&a.0));
    totals
}

/// 隣の漢字語を読みに戻した候補のうち、費用を引いた点数の上位 `SHORTLIST` 個（同点は元の順）。
fn shortlist_of(candidates: &[Candidate], scores: &[f64]) -> Vec<Candidate> {
    let mut reverted: Vec<(&Candidate, f64)> = candidates
        .iter()
        .zip(scores)
        .filter(|(c, _)| c.layout.reverted)
        .map(|(c, &s)| (c, s))
        .collect();
    reverted.sort_by(|a, b| (b.1 - b.0.cost).total_cmp(&(a.1 - a.0.cost)));
    reverted.iter().take(SHORTLIST).map(|(c, _)| (*c).clone()).collect()
}

/// 仮名のままの候補を全部採点し、隣の漢字語を読みに戻した候補の上位だけ仮名漢字変換して採点する。
fn rank<M: KanaKanjiModel>(
    model: &mut M,
    chars: &[char],
    candidates: &[Candidate],
    record: &mut RomajiSpan,
    cancel: &AtomicBool,
) -> Result<(), ProofreadError> {
    let scope = Scope::around(chars, candidates);
    let mut continuations = vec![scope.continuation(chars, None, "")];
    continuations.extend(
        candidates
            .iter()
            .map(|c| scope.continuation(chars, Some(&c.layout), &c.kana)),
    );
    // 元の文と仮名の候補を、同じ左文脈でまとめて採点する（1つずつ採点したときと同じ点数）
    let scores = lm_scores(model, &scope.prefix, &continuations, cancel)?;
    let original = scores[0];
    let mut forms: Forms = OrderedMap::new();
    for (candidate, &score) in candidates.iter().zip(&scores[1..]) {
        let key = (candidate.layout.start, candidate.layout.end, candidate.kana.clone());
        forms.insert(key, (candidate.clone(), score));
    }
    let shortlist = shortlist_of(candidates, &scores[1..]);
    let mut produced = Vec::new();
    for candidate in &shortlist {
        cancelled(cancel)?;
        produced.push((candidate.clone(), conversions(model, chars, candidate, cancel)?));
    }
    let new_forms = merge_converted(&forms, produced);
    if !new_forms.is_empty() {
        let continuations: Vec<String> = new_forms
            .iter()
            .map(|(key, c)| scope.continuation(chars, Some(&c.layout), &key.2))
            .collect();
        let new_scores = lm_scores(model, &scope.prefix, &continuations, cancel)?;
        for ((key, candidate), score) in new_forms.iter().zip(new_scores) {
            forms.insert(key.clone(), (candidate.clone(), score));
        }
    }
    record.shortlist = shortlist.len();
    record.converted_forms = new_forms.len();
    best(&forms, original, record);
    Ok(())
}

fn best(forms: &Forms, original: f64, record: &mut RomajiSpan) {
    let totals = ranked(forms);
    record.forms = forms.len();
    record.original_lm = Some(round3(original));
    record.top = totals
        .iter()
        .take(KEPT_TOP)
        .map(|(_, key, candidate, score)| TopForm {
            text: key.2.clone(),
            start: key.0,
            end: key.1,
            lm: round3(*score),
            cost: candidate.cost,
        })
        .collect();
    if let Some((total, key, candidate, _)) = totals.first() {
        record.choice = Some(RomajiChoice {
            start: key.0,
            end: key.1,
            text: key.2.clone(),
            cost: candidate.cost,
            margin: round3(total - original),
        });
    }
}

fn empty_record(chars: &[char], span: Span) -> RomajiSpan {
    let latin: String = chars[span.start..span.end].iter().collect();
    RomajiSpan {
        span: (span.start, span.end),
        romaji_word: is_romaji_word(&latin),
        latin,
        layouts: 0,
        kana_candidates: 0,
        truncated_plain: false,
        truncated_reverted: false,
        shortlist: 0,
        forms: 0,
        converted_forms: 0,
        choice: None,
        original_lm: None,
        top: Vec::new(),
        skipped: false,
    }
}

/// 英字の範囲1つを調べる。モデルに入らない長さのときは skipped にして先へ進む。
fn check_span<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    morphemes: &[Morpheme],
    span: Span,
    cancel: &AtomicBool,
) -> Result<RomajiSpan, ProofreadError> {
    let chars: Vec<char> = text.chars().collect();
    let mut record = empty_record(&chars, span);
    let mut lookup = |surface: &str| analyzer.dictionary_readings(surface);
    let (left, right) = neighbours_of(text, morphemes, span, &mut lookup)?;
    let layouts = if record.romaji_word {
        Vec::new()
    } else {
        layouts_for(&chars, span, left.as_ref(), right.as_ref())
    };
    let candidates = gather_candidates(&chars, &layouts, DEFAULT_MAX_DISTANCE);
    record.layouts = layouts.len();
    record.kana_candidates = candidates.len();
    let (selected, truncated): (Vec<Candidate>, Truncated) =
        select_for_scoring(candidates, MAX_PLAIN_SCORED, MAX_REVERTED_SCORED);
    record.truncated_plain = truncated.plain;
    record.truncated_reverted = truncated.reverted;
    if selected.is_empty() {
        return Ok(record);
    }
    match rank(model, &chars, &selected, &mut record, cancel) {
        Ok(()) => Ok(record),
        Err(ProofreadError::Model(ModelError::ContextOverflow { .. })) => Ok(RomajiSpan {
            skipped: true,
            ..empty_record_with_counts(record)
        }),
        Err(error) => Err(error),
    }
}

/// 飛ばしたときは、数（窓・候補）だけを残す（Python と同じ）。
fn empty_record_with_counts(record: RomajiSpan) -> RomajiSpan {
    RomajiSpan {
        shortlist: 0,
        forms: 0,
        converted_forms: 0,
        choice: None,
        original_lm: None,
        top: Vec::new(),
        ..record
    }
}

/// 英字の範囲ごとに候補を選ぶ（範囲どうしは独立。範囲 B の文脈には範囲 A の誤りが残ったまま）。
///
/// 調べるのは先頭から `MAX_LATIN_SPANS` 個まで。返すのは (調べた範囲の記録, 見送った範囲の数)。
pub fn check_text<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<RomajiSpan>, usize), ProofreadError> {
    let spans = find_latin_spans(text);
    if spans.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let skipped = spans.len().saturating_sub(MAX_LATIN_SPANS);
    let morphemes = analyzer.tokenize(text)?;
    let mut records = Vec::with_capacity(spans.len() - skipped);
    for span in spans.into_iter().take(MAX_LATIN_SPANS) {
        cancelled(cancel)?;
        records.push(check_span(model, analyzer, text, &morphemes, span, cancel)?);
    }
    Ok((records, skipped))
}

/// romaji 段階を実行する。余裕が `threshold` 以上の置き換えを、重ならないものだけ当てる。
pub fn run_romaji<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    threshold: f64,
    cancel: &AtomicBool,
) -> Result<RomajiOutput, ProofreadError> {
    let (spans, skipped_spans) = check_text(model, analyzer, text, cancel)?;
    let choices: Vec<SpanChoice> = spans
        .iter()
        .filter_map(|record| record.choice.as_ref())
        .map(|choice| SpanChoice {
            start: choice.start,
            end: choice.end,
            text: choice.text.clone(),
            margin: choice.margin,
        })
        .collect();
    let chosen = choose_edits(&choices, threshold);
    let edits: Vec<Edit> = chosen.iter().map(SpanChoice::edit).collect();
    let output = apply_edits(text, &edits)?;
    let chars: Vec<char> = text.chars().collect();
    let applied = chosen
        .into_iter()
        .map(|choice| RomajiEdit {
            before: chars[choice.start..choice.end].iter().collect(),
            start: choice.start,
            end: choice.end,
            after: choice.text,
            margin: choice.margin,
        })
        .collect();
    Ok(RomajiOutput {
        text: output,
        edits: applied,
        spans,
        skipped_spans,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, end: usize, after: &str) -> RomajiEdit {
        RomajiEdit {
            start,
            end,
            before: String::new(),
            after: after.into(),
            margin: 10.0,
        }
    }

    #[test]
    fn output_windows_shift_by_earlier_length_changes() {
        // 「あkいxう」: k（1..2）を「か」（同じ長さ）、x（3..4）を「くく」（1字増える）、その後ろも想定
        let output = RomajiOutput {
            text: String::new(),
            edits: vec![edit(1, 2, "かか"), edit(3, 5, "く"), edit(7, 8, "け")],
            spans: Vec::new(),
            skipped_spans: 0,
        };
        assert_eq!(
            output.output_windows(),
            vec![Span::new(1, 3), Span::new(4, 5), Span::new(7, 8)]
        );
    }
}
