//! 全文ローマ字の段階の流れ（Python の `RomajiFullFixer.fix` / `_first_pass` / `_apply` / `check_run` / `_decide`）。
//!
//! 並びごとに、左から順に直し、直した結果を次の並びの左文脈に使う。英語の行（元の文で仮名・漢字のない行）の、
//! 両隣が英単語の3字以下の小文字の語は、ほかの並びを決めた後に回す（守り）。同じ行でほかの並びを1つでも直したら
//! 普通に決め、直さなければ英語として残す（理由 english-context）。
//!
//! 大文字の語がくっついた語から来た並び（`RunKind::MultiCaps`）は、閾値を `run_threshold`（下限
//! `MULTI_CAPS_MIN_MARGIN`）にし、頭の大文字を仮名にする分け方を作らない。記号の名前のあとから始まる並びは、直すときに
//! 名前を正しい表記にする（記録の respell。後に回す並びにもある: next.jsde API wo の de。2026-11-26）。
//! 道具の名前とコマンドの語だけの並びの直後に CLI のオプションがあれば（cargo build --release）、並びを英語として残す
//! （理由 command-line。2026-11-26）。

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use nogoji_core::ReadingError;

use super::chars::{to_string, SPACE};
use super::command::looks_like_command_line;
use super::error::RomajiFullError;
use super::phrase::looks_like_english_phrase_with;
use super::record::{RomajiFullOutput, RunRecord};
use super::rules::{has_japanese_chars, is_english_word_with, run_threshold};
use super::runs::{find_run_spans_and_respellings_with, Respellings, RunKind, RunSpan, Spellings};
use super::segment::{segment_forced, ExtraWord, SegmentError, Segmentation, MAX_RUN_CHARS};
use super::spacing::{is_short_word_between_english, option_at, respelled_name};
use super::symbol_index::{bundled_symbol_names, SymbolNames};
use super::table::EnglishTable;
use super::user_tables::UserWordTables;
use crate::stage1::KanaKanjiModel;

/// 置き換える余裕の下限（Python の `DEFAULT_THRESHOLD`）
pub const DEFAULT_THRESHOLD: f64 = 4.0;

/// 文の読み（片仮名。英字を含む語は表記のまま）を返す関数。`None` なら読みを比べない。
pub type Reader<'a> = Option<&'a dyn Fn(&str) -> Result<String, ReadingError>>;

/// 全文ローマ字の段階の部品（Python の `RomajiFullFixer`）。
pub struct FullFixer<'a, M: KanaKanjiModel> {
    pub(super) model: &'a mut M,
    pub(super) table: &'a EnglishTable,
    pub(super) spellings: Spellings,
    pub(super) extra_word: ExtraWord<'a>,
    pub(super) reader: Reader<'a>,
    pub(super) cancel: &'a AtomicBool,
    /// 利用者の語から作った表（`with_user_words`）。`None` なら今までどおり
    pub(super) user: Option<&'a UserWordTables>,
}

/// 後に回した並び: (開始, 終わり, 元の文での開始, 行, 大文字の語がくっついた語の並びか, 名前の表記)
type Deferred = (usize, usize, usize, usize, bool, String);
/// 1回目の結果: (直した文, 記録, 後に回した並び)
type FirstPass = (Vec<char>, Vec<RunRecord>, Vec<Deferred>);

impl<'a, M: KanaKanjiModel> FullFixer<'a, M> {
    pub fn new(
        model: &'a mut M,
        table: &'a EnglishTable,
        extra_word: ExtraWord<'a>,
        reader: Reader<'a>,
        cancel: &'a AtomicBool,
    ) -> Self {
        Self {
            model,
            table,
            spellings: table.spellings(),
            extra_word,
            reader,
            cancel,
            user: None,
        }
    }

    /// 利用者の語（Python の `with_user_words`）を使う fixer。`user` は必ず `new` に渡した表から作ったもの
    /// （`UserWordTables::new(words, table)`。別の表から作ると、分け方の表と表記が食い違う）。
    pub fn with_user_words(self, user: &'a UserWordTables) -> Self {
        Self {
            spellings: user.spellings(self.table),
            user: Some(user).filter(|user| !user.is_empty()),
            ..self
        }
    }

    /// 並びと、記号の名前・利用者の語の表記（Python の `find_run_spans_and_respellings(…, user_names=…)`）。
    pub(super) fn run_spans(&self, chars: &[char]) -> Result<(Vec<RunSpan>, Respellings), ReadingError> {
        let names = self.user.and_then(UserWordTables::run_names);
        find_run_spans_and_respellings_with(chars, &self.spellings, self.extra_word, names)
    }

    pub(super) fn user_keys(&self) -> &BTreeSet<String> {
        static EMPTY: BTreeSet<String> = BTreeSet::new();
        self.user.map_or(&EMPTY, UserWordTables::user_keys)
    }

    pub(super) fn symbol_names(&self) -> &SymbolNames {
        match self.user {
            Some(user) => user.symbol_names(),
            None => bundled_symbol_names(),
        }
    }

    /// 直した文と、並びごとの記録（元の文での位置の順）。
    pub fn fix(&mut self, text: &str, threshold: f64) -> Result<RomajiFullOutput, RomajiFullError> {
        let english_lines: BTreeSet<usize> = text
            .split('\n')
            .enumerate()
            .filter(|(_, line)| !has_japanese_chars(&line.chars().collect::<Vec<_>>()))
            .map(|(index, _)| index)
            .collect();
        let (mut chars, mut records, deferred) = self.first_pass(text.chars().collect(), threshold, &english_lines)?;
        let converted_lines: BTreeSet<usize> = records.iter().filter(|r| r.chosen.is_some()).map(|r| r.line).collect();
        // 右から決めて、左の位置をずらさない。後に回す並びにも respell がある（名前のあとの助詞だけの続き:
        // next.jsde API wo の de。2026-11-26）
        for (start, end, orig_start, line, multi_caps, respell) in deferred.into_iter().rev() {
            let mut record = self.check_run(&chars, start, end, threshold, multi_caps)?;
            record.orig_start = orig_start;
            record.orig_end = orig_start + end - start;
            record.line = line;
            record.guard = Some(true);
            record.respell = Some(respell);
            if !converted_lines.contains(&line) {
                record.chosen = None;
                record.reason = Some("english-context".to_string());
            }
            chars = apply(chars, start, end, &record)?.0;
            records.push(record);
        }
        records.sort_by_key(|r| r.orig_start);
        Ok(RomajiFullOutput {
            text: to_string(&chars),
            records,
        })
    }

    /// 守りの候補を後に回して、ほかの並びを左から決める。
    fn first_pass(
        &mut self,
        mut chars: Vec<char>,
        threshold: f64,
        english_lines: &BTreeSet<usize>,
    ) -> Result<FirstPass, RomajiFullError> {
        let (mut records, mut deferred) = (Vec::new(), Vec::new());
        let (mut cursor, mut shift) = (0usize, 0isize);
        loop {
            let (spans, mut respellings) = self.run_spans(&chars)?;
            let Some(span) = spans.into_iter().find(|span| span.start >= cursor) else {
                return Ok((chars, records, deferred));
            };
            let (start, end) = (span.start, span.end);
            let multi_caps = span.kind == RunKind::MultiCaps;
            let line = chars[..start].iter().filter(|&&ch| ch == '\n').count();
            let orig_start = original_position(start, shift)?;
            let respell = respellings.remove(&start).unwrap_or_default();
            if english_lines.contains(&line) && self.is_guarded(&chars, start, end)? {
                deferred.push((start, end, orig_start, line, multi_caps, respell));
                cursor = end;
                continue;
            }
            let mut record = self.check_run(&chars, start, end, threshold, multi_caps)?;
            record.orig_start = orig_start;
            record.orig_end = original_position(end, shift)?;
            record.line = line;
            record.respell = Some(respell);
            let (next_chars, next_cursor, delta) = apply(chars, start, end, &record)?;
            records.push(record);
            (chars, cursor) = (next_chars, next_cursor);
            shift += delta;
        }
    }

    /// 道具の名前とコマンドの語だけの並びのあとに、空白とオプションが続くか（cargo build --release、pip install -r。
    /// 2026-11-26）。表は分け方の表でなく、fixer に渡した表で見る。
    fn is_command_line(&self, chars: &[char], end: usize, run: &str) -> bool {
        let option_after = chars.get(end) == Some(&SPACE) && option_at(chars, end + 1, true);
        option_after && looks_like_command_line(run, self.table)
    }

    fn is_guarded(&self, chars: &[char], start: usize, end: usize) -> Result<bool, ReadingError> {
        let english = |word: &str| is_english_word_with(word, self.table, self.user_keys(), self.extra_word);
        is_short_word_between_english(chars, start, end, english)
    }

    /// 並び1つを調べた記録（位置と行はまだ入れない）。`multi_caps` は、並びが大文字の語がくっついた語から来たか
    /// （閾値は `run_threshold`、頭の大文字を仮名にする分け方を作らない。記録にも残す）。
    pub fn check_run(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        threshold: f64,
        multi_caps: bool,
    ) -> Result<RunRecord, RomajiFullError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(RomajiFullError::Cancelled);
        }
        let started = Instant::now();
        let mut record = self.decide(chars, (start, end), run_threshold(threshold, multi_caps), multi_caps)?;
        record.multi_caps = multi_caps;
        record.latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(record)
    }

    fn decide(
        &mut self,
        chars: &[char],
        (start, end): (usize, usize),
        threshold: f64,
        multi_caps: bool,
    ) -> Result<RunRecord, RomajiFullError> {
        let run = &chars[start..end];
        let record = RunRecord::new(to_string(run));
        if run.len() > MAX_RUN_CHARS {
            return Ok(record.with_reason("too-long"));
        }
        let (phrase_table, phrase_names) = match self.user {
            Some(user) => (user.phrase_table(self.table), user.phrase_names()),
            None => (self.table, &super::sections::bundled_sections().multi_word_names),
        };
        if looks_like_english_phrase_with(&record.run, phrase_table, self.extra_word, phrase_names)? {
            return Ok(record.with_reason("english-phrase"));
        }
        if self.is_command_line(chars, end, &record.run) {
            return Ok(record.with_reason("command-line"));
        }
        let (segment_table, forced) = match self.user {
            Some(user) => (user.segment_table(self.table), user.forced()),
            None => (self.table, None),
        };
        let segmentations = match segment_forced(run, segment_table, self.extra_word, !multi_caps, forced) {
            Ok(found) => found,
            Err(SegmentError::TooLong { .. }) => return Ok(record.with_reason("too-long")),
            Err(SegmentError::Reading(error)) => return Err(error.into()),
        };
        let usable: Vec<Segmentation> = segmentations
            .iter()
            .filter(|s| s.pieces.iter().any(|p| p.is_kana()))
            .cloned()
            .collect();
        let mut record = RunRecord {
            segmentations: Some(segmentations.len()),
            usable: Some(usable.len()),
            ..record
        };
        if segmentations.is_empty() {
            return Ok(record.with_reason("unparseable"));
        }
        if usable.is_empty() {
            return Ok(record.with_reason("english-only"));
        }
        self.rank(chars, start, end, &usable, threshold, &mut record)?;
        Ok(record)
    }
}

/// 元の文での位置（置き換えで増えた長さ `shift` を引く）。負になるのは規則の食い違いなので、エラーにする。
fn original_position(position: usize, shift: isize) -> Result<usize, RomajiFullError> {
    let original = isize::try_from(position).ok().and_then(|p| p.checked_sub(shift));
    original
        .and_then(|p| usize::try_from(p).ok())
        .ok_or(RomajiFullError::NegativePosition { position, shift })
}

/// 記録の `chosen` を当てる。(新しい文, 置き換えの後ろの位置, 長さの増減)。直さないなら文はそのまま。
/// 記録の respell（並びの直前の記号の名前の正しい表記。同じ長さ）があれば、名前もその表記にする。
///
/// 消す空白と句読点の範囲が文の外に出たら（規則の食い違い）エラー。
fn apply(
    chars: Vec<char>,
    start: usize,
    end: usize,
    record: &RunRecord,
) -> Result<(Vec<char>, usize, isize), RomajiFullError> {
    let Some(chosen) = &record.chosen else {
        return Ok((chars, end, 0));
    };
    let [left, right] = record.absorb;
    let respell = respelled_name(
        &chars,
        start,
        record.respell.as_deref().unwrap_or_default(),
        left,
        &record.punct_before,
    );
    let replacement: Vec<char> = format!("{respell}{}{chosen}{}", record.punct_before, record.punct)
        .chars()
        .collect();
    let from = start.checked_sub(left + record.punct_before.chars().count() + respell.chars().count());
    let to = end + right + record.punct.chars().count();
    let Some(from) = from.filter(|_| to <= chars.len()) else {
        return Err(RomajiFullError::OutOfRange {
            start,
            end: to,
            length: chars.len(),
        });
    };
    let mut next = Vec::with_capacity(chars.len() + replacement.len());
    next.extend_from_slice(&chars[..from]);
    next.extend_from_slice(&replacement);
    next.extend_from_slice(&chars[to..]);
    let delta = replacement.len() as isize - (to - from) as isize;
    Ok((next, from + replacement.len(), delta))
}
