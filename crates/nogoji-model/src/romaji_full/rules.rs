//! 全文ローマ字の段階の、モデルを使わない判断（候補の選び方・変換の検査・英単語らしさ）。Python の `romaji_full_rules` と同じ。
//!
//! 空白と句読点の扱いは `spacing`。

use std::collections::BTreeSet;

use nogoji_core::ReadingError;

use super::chars::{is_alpha_word, is_ascii_alpha_word, lower, to_string};
use super::kana::is_readable;
use super::segment::{is_function_word, ExtraWord, MIN_EXTRA_WORD_CHARS};
use super::table::EnglishTable;
use crate::romaji::round3;
use crate::zenz_text::{is_japanese, is_latin, to_katakana};

/// 表の語を仮名にした候補の罰（1語ごと）
pub const TABLE_PENALTY: f64 = 3.0;
/// 並び全体（空白なし）が、表にはないが Sudachi 辞書にある英単語のとき（demo・memo・cafe）の罰
pub const KNOWN_WORD_PENALTY: f64 = 6.0;
/// 変換の出力の読み（Sudachi）が、渡した読みと違うときの罰（字が抜けた変換が、短いぶん有利になるのを抑える）
pub const READING_MISMATCH_PENALTY: f64 = 4.0;
/// 大文字の語がくっついた語の並び（AppDelegate のような識別子を壊しやすい）を置き換えるのに要る、最小の余裕。
/// 閾値がこれより大きければ閾値を使う（`run_threshold`。2026-11-25）
pub const MULTI_CAPS_MIN_MARGIN: f64 = 6.0;
/// 記録の余裕を丸める桁。置き換えるかは丸めた値で決める（`round_margin`）
pub const MARGIN_DIGITS: usize = 3;
const SENTENCE_END_MARK: char = '。';
const ADDED_PUNCTUATION: &str = "。、！？!?,.";
/// 読みを比べるときに外す、区切りの字（英単語の隣に戻した空白と "-"）
const MARK_CHARS: &str = " -";

/// 並びを置き換える候補1つ。
#[derive(Debug, Clone, PartialEq)]
pub struct RunOption {
    /// 並びを置き換える文字列
    pub text: String,
    /// 言語モデルの点数（採点の前は 0）
    pub lm: f64,
    pub converted_table_words: usize,
    /// `KNOWN_WORD_PENALTY`・`READING_MISMATCH_PENALTY` の和
    pub extra_penalty: f64,
}

/// 罰を引いた点数。
pub fn total(option: &RunOption) -> f64 {
    option.lm - TABLE_PENALTY * option.converted_table_words as f64 - option.extra_penalty
}

/// いちばん良い候補と、その余裕（罰を引いた点数 − 元の点数）。候補がなければ `None`。
/// 同点なら先の候補（Python の `max`）。置き換えるかどうか（余裕が閾値以上か）は呼ぶ側が決める。
pub fn best_option(original_lm: f64, options: &[RunOption]) -> Option<(&RunOption, f64)> {
    let mut best: Option<&RunOption> = None;
    for option in options {
        if best.map_or(true, |current| total(option) > total(current)) {
            best = Some(option);
        }
    }
    best.map(|option| (option, total(option) - original_lm))
}

/// 置き換える候補（なければ `None`）と、その余裕（候補がなければ `None`）。Python の `choose`。
pub fn choose(original_lm: f64, options: &[RunOption], threshold: f64) -> (Option<&RunOption>, Option<f64>) {
    match best_option(original_lm, options) {
        Some((option, margin)) => ((margin >= threshold).then_some(option), Some(margin)),
        None => (None, None),
    }
}

/// 並びに使う閾値。大文字の語がくっついた語の並びは `MULTI_CAPS_MIN_MARGIN` 以上（Python の `run_threshold`）。
pub fn run_threshold(threshold: f64, multi_caps: bool) -> f64 {
    if multi_caps {
        threshold.max(MULTI_CAPS_MIN_MARGIN)
    } else {
        threshold
    }
}

/// 余裕を `MARGIN_DIGITS` 桁に丸める（Python の `round(margin, 3)`。記録と同じ値で閾値と比べる）。
pub fn round_margin(value: f64) -> f64 {
    round3(value)
}

/// 出力の英字が、英単語をこの順につないだものと同じか（変換で英単語が変わる・消える・増えるのを防ぐ）。
pub fn english_preserved(output: &str, words: &[&str]) -> bool {
    let letters: String = output.chars().filter(|&ch| is_latin(ch)).collect();
    letters == words.concat()
}

fn count(text: &str, mark: char) -> usize {
    text.chars().filter(|&ch| ch == mark).count()
}

/// 変換が足した句読点を扱う。末尾に足した句点は外し、それ以外の句読点を足した変換は捨てる（`None`）。
pub fn clean_conversion(output: &str, reading: &str) -> Option<String> {
    let mut output = output.to_string();
    if output.ends_with(SENTENCE_END_MARK) && !reading.ends_with(SENTENCE_END_MARK) {
        output.pop();
    }
    let added = ADDED_PUNCTUATION
        .chars()
        .any(|mark| count(&output, mark) > count(reading, mark));
    (!added && !output.is_empty()).then_some(output)
}

/// 出力の読みと、渡した読みが同じか。英字は比べない（英単語は `english_preserved` で確かめる）。
pub fn reading_matches(output_reading: &str, reading: &str) -> bool {
    let strip = |text: &str| -> String {
        to_katakana(text)
            .chars()
            .filter(|&ch| !is_latin(ch) && !MARK_CHARS.contains(ch))
            .collect()
    };
    strip(output_reading) == strip(reading)
}

pub fn has_japanese_chars(text: &[char]) -> bool {
    text.iter().any(|&ch| is_japanese(ch))
}

/// 英単語らしいか: 大文字で始まる ASCII の語、表の語、短い英単語、extra_word の英単語、ローマ字として読めない語。
pub fn is_english_word(word: &str, table: &EnglishTable, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    is_english_word_with(word, table, &BTreeSet::new(), extra_word)
}

/// `is_english_word` の、利用者の英字だけの語の鍵（`user_keys`）を表の語と同じに数えるもの。
pub fn is_english_word_with(
    word: &str,
    table: &EnglishTable,
    user_keys: &BTreeSet<String>,
    extra_word: ExtraWord,
) -> Result<bool, ReadingError> {
    let chars: Vec<char> = word.chars().collect();
    if chars.first().is_some_and(char::is_ascii_uppercase) && is_ascii_alpha_word(&chars) {
        return Ok(true);
    }
    let lowered = lower(&chars);
    let lower_text = to_string(&lowered);
    if table.contains(&lower_text) || user_keys.contains(&lower_text) || is_function_word(&lower_text) {
        return Ok(true);
    }
    if let Some(extra) = extra_word {
        if lowered.len() >= MIN_EXTRA_WORD_CHARS && extra(&lower_text)? {
            return Ok(true);
        }
    }
    Ok(is_alpha_word(&lowered) && !is_readable(&lowered))
}

/// 並び全体が、表にはないが extra_word にある英単語か（KNOWN_WORD_PENALTY の対象）。
pub fn is_known_english(run: &str, table: &EnglishTable, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    is_known_english_with(run, table, &BTreeSet::new(), extra_word)
}

/// `is_known_english` の、利用者の英字だけの語の鍵（打ったままの並びで比べる）を表の語と同じに扱うもの。
pub fn is_known_english_with(
    run: &str,
    table: &EnglishTable,
    user_keys: &BTreeSet<String>,
    extra_word: ExtraWord,
) -> Result<bool, ReadingError> {
    let Some(extra) = extra_word else {
        return Ok(false);
    };
    let chars: Vec<char> = run.chars().collect();
    if table.contains(run) || user_keys.contains(run) || chars.len() < MIN_EXTRA_WORD_CHARS || !is_alpha_word(&chars) {
        return Ok(false);
    }
    extra(run)
}
