//! 漢字の並びの読みの候補（Python の試作 `sk-probe/collect.py` の `joined_readings` と同じ）。
//!
//! 字ごとに漢字1字の語の読み（1〜`MAX_CHAR_READING_KANA` 字）を1つずつ選んでつなぎ、つないだ読みが
//! 漢字2字以上の語1つの読み（種類 1）か、そうした語2つの読みをつないだもの（種類 2。どちらの語の読みも2字以上）
//! であるものだけを残す。つなぐ途中で、どの語の読みにもなりえない並びは先を作らない（頭での刈り込み）。
//!
//! 並びは (種類, −重み, 読み) の順。重みは字ごとの ln(1 + その読みの語の数) の和（ありふれた読みほど大きい）。
//! 同じ読みが違う選び方で2回できたら、2つとも残す（試作と同じ。上限で切る前に重なりを除かない）。
//!
//! 探す途中は、読みを1字1バイトの並び（`index::encode`）のまま扱い、索引もバイトで引く（一歩ごとに文字列を作らない）。

use std::sync::atomic::{AtomicBool, Ordering};

use super::index::{decode, encode, KanjiReadingIndex};
use crate::error::ProofreadError;

/// 1字の読みの長さの上限（仮名の字数。Python の `MAX_SEG_KANA`）
pub const MAX_CHAR_READING_KANA: usize = 3;
/// 種類 2 で、2つの語のそれぞれの読みの長さの下限（仮名の字数。1字1バイトなのでバイト数と同じ）
const MIN_WORD_READING_KANA: usize = 2;
/// 読みを探すときに試す選び方（途中のものを含む）の数の上限。超えたら、そこまでに見つけた読みだけを使う
/// （試作には上限がない。dev の並び 176 個では、どれも上限に届かなかった）
pub const MAX_READING_SEARCH_STEPS: usize = 200_000;
/// 取り消しを確かめる間隔（試す選び方の数）
const CANCEL_CHECK_STEPS: usize = 1_024;

/// 読みの種類（並びの順の1つ目）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReadingKind {
    /// 漢字2字以上の語1つの読み
    OneWord = 1,
    /// 漢字2字以上の語2つの読みをつないだもの
    TwoWords = 2,
}

/// 並びの読みの候補1つ。
#[derive(Debug, Clone, PartialEq)]
pub struct JoinedReading {
    /// 読み（平仮名）
    pub reading: String,
    pub kind: ReadingKind,
    /// 重み（字ごとの ln(1 + 語の数) の和）
    pub weight: f64,
}

/// 並びの読みの候補を探した結果。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpanReadings {
    /// (種類, −重み, 読み) の順に並べた候補（すべて。上限で切るのは使う側）
    pub readings: Vec<JoinedReading>,
    /// 試す選び方の数が上限（`MAX_READING_SEARCH_STEPS` か、呼び出し側が渡した上限）に達して、探すのをやめたか
    pub search_capped: bool,
    /// 試した選び方の数（上限まで）
    pub steps: usize,
}

/// 1字の読み（1バイトずつ）と重み ln(1 + 語の数)。1〜`MAX_CHAR_READING_KANA` 字の読みだけ。
fn char_options(index: &KanjiReadingIndex, ch: char) -> Vec<(Vec<u8>, f64)> {
    index
        .char_readings(ch)
        .iter()
        .filter(|(reading, _)| (1..=MAX_CHAR_READING_KANA).contains(&reading.chars().count()))
        .filter_map(|(reading, count)| Some((encode(reading)?, (1.0 + *count as f64).ln())))
        .collect()
}

/// `key` の先に読みをつないで、語1つか2つの読みになりうるか（Python の `live`）。
fn is_live(index: &KanjiReadingIndex, key: &[u8]) -> bool {
    if index.is_word_prefix_key(key) || index.is_word_key(key) {
        return true;
    }
    (MIN_WORD_READING_KANA..key.len()).any(|split| {
        let (head, tail) = key.split_at(split);
        index.is_word_key(head) && (index.is_word_prefix_key(tail) || index.is_word_key(tail))
    })
}

/// つないだ読みの種類。語1つの読みでも語2つの読みでもなければ `None`。
fn kind_of(index: &KanjiReadingIndex, key: &[u8]) -> Option<ReadingKind> {
    if index.is_word_key(key) {
        return Some(ReadingKind::OneWord);
    }
    let last = key.len().saturating_sub(MIN_WORD_READING_KANA - 1);
    (MIN_WORD_READING_KANA..last)
        .any(|split| {
            let (head, tail) = key.split_at(split);
            index.is_word_key(head) && index.is_word_key(tail)
        })
        .then_some(ReadingKind::TwoWords)
}

struct Search<'a> {
    index: &'a KanjiReadingIndex,
    options: Vec<Vec<(Vec<u8>, f64)>>,
    cancel: &'a AtomicBool,
    max_steps: usize,
    /// 今つないでいる読み
    key: Vec<u8>,
    found: Vec<(Vec<u8>, ReadingKind, f64)>,
    steps: usize,
    capped: bool,
    cancelled: bool,
}

impl Search<'_> {
    /// 次の選び方を試してよいか（上限と、`CANCEL_CHECK_STEPS` ごとの取り消し）。
    fn may_step(&mut self) -> bool {
        if self.steps >= self.max_steps {
            self.capped = true;
        } else if self.steps % CANCEL_CHECK_STEPS == 0 && self.cancel.load(Ordering::Relaxed) {
            self.cancelled = true;
        }
        self.steps += 1;
        !self.capped && !self.cancelled
    }

    /// 字 `position` から先の読みを選ぶ（Python の `dfs`。重みは字の順に足す）。
    fn visit(&mut self, position: usize, weight: f64) {
        if position == self.options.len() {
            if let Some(kind) = kind_of(self.index, &self.key) {
                self.found.push((self.key.clone(), kind, weight));
            }
            return;
        }
        for choice in 0..self.options[position].len() {
            if !self.may_step() {
                return;
            }
            let length = self.key.len();
            let part_weight = self.options[position][choice].1;
            self.key.extend_from_slice(&self.options[position][choice].0);
            if is_live(self.index, &self.key) {
                self.visit(position + 1, weight + part_weight);
            }
            self.key.truncate(length);
        }
    }
}

/// 漢字の並び `surface` の読みの候補を、(種類, −重み, 読み) の順に返す。どれかの字に読みがなければ空。
/// 取り消しは `CANCEL_CHECK_STEPS` 回の選び方ごとに確かめる（立っていたら `ProofreadError::Cancelled`）。
pub fn span_readings(
    index: &KanjiReadingIndex,
    surface: &str,
    cancel: &AtomicBool,
) -> Result<SpanReadings, ProofreadError> {
    span_readings_limited(index, surface, MAX_READING_SEARCH_STEPS, cancel)
}

/// `span_readings` の、試す選び方の上限を `max_steps` にしたもの（試験のため）。
pub fn span_readings_limited(
    index: &KanjiReadingIndex,
    surface: &str,
    max_steps: usize,
    cancel: &AtomicBool,
) -> Result<SpanReadings, ProofreadError> {
    let options: Vec<Vec<(Vec<u8>, f64)>> = surface.chars().map(|ch| char_options(index, ch)).collect();
    if options.is_empty() || options.iter().any(Vec::is_empty) {
        return Ok(SpanReadings::default());
    }
    let mut search = Search {
        index,
        options,
        cancel,
        max_steps,
        key: Vec::new(),
        found: Vec::new(),
        steps: 0,
        capped: false,
        cancelled: false,
    };
    search.visit(0, 0.0);
    if search.cancelled {
        return Err(ProofreadError::Cancelled);
    }
    // 1字1バイトの並びのバイトの順は、読みの字の順と同じ
    let mut found = search.found;
    found.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.total_cmp(&a.2)).then_with(|| a.0.cmp(&b.0)));
    let readings = found
        .into_iter()
        .map(|(key, kind, weight)| JoinedReading {
            reading: decode(&key),
            kind,
            weight,
        })
        .collect();
    Ok(SpanReadings {
        readings,
        search_capped: search.capped,
        steps: search.steps.min(max_steps),
    })
}
