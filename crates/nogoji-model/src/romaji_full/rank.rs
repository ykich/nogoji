//! 分け方ごとに zenz で変換し、元の並びと候補を採点して選ぶ（Python の `_rank` / `_options` / `convert` / `_score` /
//! `lm_context`）。
//!
//! 点数は romaji 段階と同じ（続きのトークンの対数確率の和。長さで割らない）。採点は Python と同じく、プロンプトを
//! 1回評価して候補を順に採点する `score_outputs` を使う（まとめた評価の別のコンテキストは使わない）。

use std::sync::atomic::Ordering;

use super::chars::{to_string, SPACE};
use super::error::RomajiFullError;
use super::fixer::FullFixer;
use super::record::{OptionRecord, RunRecord};
use super::rules::{
    best_option, clean_conversion, english_preserved, is_known_english_with, reading_matches, round_margin, RunOption,
    KNOWN_WORD_PENALTY, READING_MISMATCH_PENALTY,
};
use super::runs::sentence_dots;
use super::segment::Segmentation;
use super::spacing::{absorbed_spaces_with, punctuation_after, punctuation_before};
use crate::error::ModelError;
use crate::romaji::ordered::OrderedMap;
use crate::romaji::round3;
use crate::stage1::KanaKanjiModel;
use crate::zenz_text::{build_prompt, sentence_span, LEFT_CONTEXT_TAG};

const MAX_NEW_TOKENS_MARGIN: usize = 4;
/// 採点に使う左右の文脈の長さ（文の中だけ）
const LM_LEFT_CHARS: usize = 40;
const LM_RIGHT_CHARS: usize = 20;

/// 変換で捨てた数（記録の `invalid_conversions` など）。
struct OptionStats {
    invalid: usize,
    duplicate: usize,
    mismatched: usize,
}

impl<M: KanaKanjiModel> FullFixer<'_, M> {
    /// 候補を作って採点し、記録に書き込む。コンテキストに入らなければ理由 `overflow: …`。
    pub(super) fn rank(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        usable: &[Segmentation],
        threshold: f64,
        record: &mut RunRecord,
    ) -> Result<(), RomajiFullError> {
        match self.rank_inner(chars, (start, end), usable, threshold, record) {
            Err(RomajiFullError::Model(error @ ModelError::ContextOverflow { .. })) => {
                // Python では例外で抜けるので、数え途中の記録は残らない
                record.invalid_conversions = None;
                record.duplicate_conversions = None;
                record.reading_mismatches = None;
                record.reason = Some(format!("overflow: {error}"));
                Ok(())
            }
            other => other,
        }
    }

    fn rank_inner(
        &mut self,
        chars: &[char],
        (start, end): (usize, usize),
        usable: &[Segmentation],
        threshold: f64,
        record: &mut RunRecord,
    ) -> Result<(), RomajiFullError> {
        let (options, stats) = self.options(chars, start, end, usable)?;
        record.invalid_conversions = Some(stats.invalid);
        record.duplicate_conversions = Some(stats.duplicate);
        record.reading_mismatches = Some(stats.mismatched);
        if options.is_empty() {
            record.reason = Some("no-valid-conversion".to_string());
            return Ok(());
        }
        let (original_lm, options) = self.score(chars, start, end, options)?;
        let (best, margin) = best_option(original_lm, &options).ok_or(RomajiFullError::NoBestOption)?;
        // 記録と同じ丸めた値で比べる（materialize と食い違わないように）
        let margin = round_margin(margin);
        let chosen = (margin >= threshold).then_some(best);
        let [left, right] = {
            let (left, right) = absorbed_spaces_with(chars, start, end, &best.text, self.symbol_names());
            [left, right]
        };
        let dot = sentence_dots(chars).contains(&end);
        record.chosen = chosen.map(|o| o.text.clone());
        record.best = Some(best.text.clone());
        record.margin = Some(margin);
        record.original_lm = Some(round3(original_lm));
        record.absorb = [left, right];
        record.punct = punctuation_after(chars, end, &best.text, right, dot).to_string();
        record.punct_before = punctuation_before(chars, start, &best.text, left).to_string();
        record.options = option_records(&options);
        Ok(())
    }

    /// 変換した候補（lm は未採点の 0）と、捨てた数。同じ表記は、罰の小さいほうを残す。
    fn options(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        usable: &[Segmentation],
    ) -> Result<(Vec<RunOption>, OptionStats), RomajiFullError> {
        let run = to_string(&chars[start..end]);
        let known = if is_known_english_with(&run, self.table, self.user_keys(), self.extra_word)? {
            KNOWN_WORD_PENALTY
        } else {
            0.0
        };
        let mut found: OrderedMap<String, RunOption> = OrderedMap::new();
        let (mut invalid, mut duplicate) = (0, 0);
        for seg in usable {
            let Some(output) = self.convert(chars, start, end, seg)? else {
                invalid += 1;
                continue;
            };
            let mismatch = if self.reading_ok(&output, seg)? {
                0.0
            } else {
                READING_MISMATCH_PENALTY
            };
            let option = RunOption {
                text: output.clone(),
                lm: 0.0,
                converted_table_words: seg.converted_table_words,
                extra_penalty: known + mismatch,
            };
            if let Some(current) = found.get(&output) {
                duplicate += 1;
                let worse = (option.converted_table_words, option.extra_penalty)
                    >= (current.converted_table_words, current.extra_penalty);
                if worse {
                    continue;
                }
            }
            found.insert(output, option);
        }
        let mismatched = found.values().filter(|o| o.extra_penalty - known > 0.0).count();
        let stats = OptionStats {
            invalid,
            duplicate,
            mismatched,
        };
        Ok((found.into_values(), stats))
    }

    fn reading_ok(&self, output: &str, seg: &Segmentation) -> Result<bool, RomajiFullError> {
        let Some(reader) = self.reader else {
            return Ok(true);
        };
        Ok(reading_matches(&reader(output)?, &seg.reading()))
    }

    /// 分け方1つを zenz で変換する（左右の文脈つき、貪欲法）。英単語が出力にそのまま同じ順で残らなければ `None`。
    fn convert(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        seg: &Segmentation,
    ) -> Result<Option<String>, RomajiFullError> {
        let reading = seg.reading();
        let prompt = build_prompt(&to_string(&chars[..start]), &to_string(&chars[end..]), &reading)
            .ok_or(RomajiFullError::Model(ModelError::EmptyPrompt))?;
        let max_new_tokens = reading.chars().count() + MAX_NEW_TOKENS_MARGIN;
        let output = self
            .model
            .greedy(&prompt, max_new_tokens, self.cancel)?
            .ok_or(RomajiFullError::Cancelled)?;
        let Some(output) = clean_conversion(&output, &reading) else {
            return Ok(None);
        };
        if !english_preserved(&output, &seg.english_words()) {
            return Ok(None);
        }
        Ok(seg.restore_marks(&output))
    }

    /// 元の並びと各候補を、同じ左文脈・同じ右の続きで採点する。消す空白は候補の側から除く。
    fn score(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        options: Vec<RunOption>,
    ) -> Result<(f64, Vec<RunOption>), RomajiFullError> {
        let left_space = usize::from(start > 0 && chars[start - 1] == SPACE);
        let right_space = usize::from(end < chars.len() && chars[end] == SPACE);
        let (prefix, right) = self.lm_context(chars, start - left_space, end + right_space)?;
        let mut continuations = vec![to_string(&chars[start - left_space..end + right_space]) + &right];
        for option in &options {
            let (left, right_absorbed) = absorbed_spaces_with(chars, start, end, &option.text, self.symbol_names());
            let spaces = |count: usize| SPACE.to_string().repeat(count);
            continuations
                .push(spaces(left_space - left) + &option.text + &spaces(right_space - right_absorbed) + &right);
        }
        let scores = self.lm_scores(&prefix, &continuations)?;
        let (&original, rest) = scores
            .split_first()
            .ok_or(RomajiFullError::Model(ModelError::EmptyPrompt))?;
        let scored = options
            .into_iter()
            .zip(rest)
            .map(|(o, &lm)| RunOption { lm, ..o })
            .collect();
        Ok((original, scored))
    }

    /// 採点の左文脈と右の続き。右は文の終わりか、次のローマ字の並びの手前まで。
    fn lm_context(&self, chars: &[char], start: usize, end: usize) -> Result<(String, String), RomajiFullError> {
        let last = chars.len().saturating_sub(1);
        let sentence_start = sentence_span(chars, start.min(last))
            .map_or(start, |s| s.start)
            .min(start);
        let sentence_end = sentence_span(chars, end.saturating_sub(1))
            .map_or(end, |s| s.end)
            .max(end);
        let next_run = self
            .run_spans(chars)?
            .0
            .into_iter()
            .map(|s| s.start)
            .find(|&s| s >= end);
        let limit = [Some(sentence_end), Some(end + LM_RIGHT_CHARS), next_run]
            .into_iter()
            .flatten()
            .min();
        let right_end = end.max(limit.unwrap_or(end));
        let prefix_start = sentence_start.max(start.saturating_sub(LM_LEFT_CHARS));
        Ok((
            to_string(&chars[prefix_start..start]),
            to_string(&chars[end..right_end.min(chars.len())]),
        ))
    }

    fn lm_scores(&mut self, prefix: &str, continuations: &[String]) -> Result<Vec<f64>, RomajiFullError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(RomajiFullError::Cancelled);
        }
        let prompt = format!("{LEFT_CONTEXT_TAG}{prefix}");
        let outputs: Vec<&str> = continuations.iter().map(String::as_str).collect();
        let scores = self.model.score_outputs(&prompt, &outputs)?;
        if scores.len() != outputs.len() {
            return Err(RomajiFullError::Model(ModelError::Llama {
                operation: "採点",
                message: format!("点数の数が候補の数と違う: {} / {}", scores.len(), outputs.len()),
            }));
        }
        Ok(scores)
    }
}

/// 記録の options（点数の高い順。同点は作った順。点数は丸めてから並べる。Python と同じ）。
fn option_records(options: &[RunOption]) -> Vec<OptionRecord> {
    let mut records: Vec<OptionRecord> = options
        .iter()
        .map(|o| OptionRecord {
            text: o.text.clone(),
            lm: round3(o.lm),
            table: o.converted_table_words,
            extra: o.extra_penalty,
        })
        .collect();
    records.sort_by(|a, b| b.lm.partial_cmp(&a.lm).unwrap_or(std::cmp::Ordering::Equal));
    records
}
