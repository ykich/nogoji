//! 判定役のための、記録の当て直し（Python の `romaji_full_judge.apply_records` / `record_edit` / `run_pairs`）。
//!
//! - 当てるのは当てた並び（chosen のある記録）だけ。置き換えは `materialize` と同じ形（`record_edit`）で、best ではなく
//!   chosen を当てる。手前の "," の置き換えは記録の値でなく元の文から求め直す（前の並びを戻したとき、その "," が
//!   前の並びの punct で置き換わらなくなるため）
//! - 前の並びの punct と次の並びの手前の「、」が同じ "," に重なるときは、前のほうを使う。それより深く重なる、または
//!   文の外を指す記録（始まりか終わりが文の外）は「記録が文と合わない」（`RecordMismatch`。Python の ValueError）

use nogoji_core::{apply_edits, Edit, Span};
use thiserror::Error;

use super::chars::to_chars;
use super::judge::Mode;
use super::materialize::record_edit;
use super::record::RunRecord;

/// 前の並びの punct と重なってよい、並びの手前の句読点
const JAPANESE_COMMA: char = '、';

/// 記録が文と合わない（置き換えが重なる・文の外）。判定役は判定せずに fixer の出力を通す（契約 6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("記録が文と合わない")]
pub struct RecordMismatch;

/// 記録1つの置き換え。並びの始まりが文の外なら合わない（Python の `apply_records` の ValueError と同じ）。
fn edit_of(chars: &[char], record: &RunRecord, chosen: &str) -> Result<Edit, RecordMismatch> {
    if record.orig_start > chars.len() {
        return Err(RecordMismatch);
    }
    record_edit(chars, record, chosen).map_err(|_| RecordMismatch)
}

/// 当てた並びの置き換え（元の文の位置の順）。重なりは「、」1字だけ許し、前のほうを使う。
fn applied_edits(chars: &[char], records: &[&RunRecord]) -> Result<Vec<Edit>, RecordMismatch> {
    let mut found = records
        .iter()
        .filter_map(|record| record.chosen.as_deref().map(|chosen| edit_of(chars, record, chosen)))
        .collect::<Result<Vec<Edit>, _>>()?;
    found.sort_by_key(|edit| edit.start); // 安定な並べ替え（Python の sorted と同じ）
    let mut edits: Vec<Edit> = Vec::with_capacity(found.len());
    for edit in found {
        let edit = match edits.last() {
            Some(last) if edit.start < last.end => {
                let cut = last.end - edit.start;
                if cut > 1 || !edit.replacement.starts_with(JAPANESE_COMMA) {
                    return Err(RecordMismatch);
                }
                let text: String = edit.replacement.chars().skip(cut).collect();
                Edit::new(edit.start + cut, edit.end, text)
            }
            _ => edit,
        };
        if edit.end > chars.len() {
            return Err(RecordMismatch);
        }
        edits.push(edit);
    }
    Ok(edits)
}

fn apply(source: &str, chars: &[char], records: &[&RunRecord]) -> Result<String, RecordMismatch> {
    let edits = applied_edits(chars, records)?;
    apply_edits(source, &edits).map_err(|_| RecordMismatch)
}

/// 当てた並び（chosen のある記録）だけを元の文に当てた文（Python の `apply_records`）。
pub fn apply_records(source: &str, records: &[RunRecord]) -> Result<String, RecordMismatch> {
    let records: Vec<&RunRecord> = records.iter().collect();
    apply(source, &to_chars(source), &records)
}

/// `apply_records` の文と、置き換えた範囲（出力の文の文字の番号。段階2 から守る範囲）。
///
/// 範囲は実際に当てた置き換えから求める（記録の punct_before は、前の並びを戻すと当てた置き換えと食い違うため）。
pub fn apply_records_with_windows(source: &str, records: &[RunRecord]) -> Result<(String, Vec<Span>), RecordMismatch> {
    let chars = to_chars(source);
    let records: Vec<&RunRecord> = records.iter().collect();
    let edits = applied_edits(&chars, &records)?;
    let text = apply_edits(source, &edits).map_err(|_| RecordMismatch)?;
    Ok((text, output_windows(&edits)))
}

/// 置き換え（元の文の位置の順・重ならない）の、置き換えた後の文での範囲。
fn output_windows(edits: &[Edit]) -> Vec<Span> {
    let mut shift: isize = 0;
    let mut windows = Vec::with_capacity(edits.len());
    for edit in edits {
        let length = edit.replacement.chars().count();
        let start = edit.start.saturating_add_signed(shift);
        windows.push(Span::new(start, start + length));
        shift += length as isize - (edit.end - edit.start) as isize;
    }
    windows
}

/// records の `index` 番の並びを当てる前と後の行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPair {
    pub index: usize,
    pub before: String,
    pub after: String,
}

/// 元の文で `position` より前の改行の数（並びの行の番号。Python の `text.count("\n", 0, position)`）。
pub(super) fn line_number(chars: &[char], position: usize) -> usize {
    chars[..position.min(chars.len())]
        .iter()
        .filter(|&&ch| ch == '\n')
        .count()
}

fn line_of(text: &str, number: usize) -> Result<String, RecordMismatch> {
    text.split('\n').nth(number).map(str::to_string).ok_or(RecordMismatch)
}

/// 当てた並びごとの (前の行, 後の行)（Python の `run_pairs`）。行は並びのある1行だけ（置き換えは改行を増減しない）。
///
/// - `Mode::LeaveOneOut`: 後 = 当てた並び全部を当てた文、前 = その並びだけを外して残りを全部当てた文
/// - `Mode::Isolated`: 後 = 元の文にその並びだけを当てた文、前 = 元の文
pub fn run_pairs(source: &str, records: &[RunRecord], mode: Mode) -> Result<Vec<RunPair>, RecordMismatch> {
    let chars = to_chars(source);
    let applied: Vec<usize> = (0..records.len()).filter(|&i| records[i].chosen.is_some()).collect();
    let pick = |skip: Option<usize>, only: Option<usize>| -> Vec<&RunRecord> {
        applied
            .iter()
            .filter(|&&j| Some(j) != skip && only.map_or(true, |i| i == j))
            .map(|&j| &records[j])
            .collect()
    };
    let everything = match mode {
        Mode::LeaveOneOut => apply(source, &chars, &pick(None, None))?,
        Mode::Isolated => String::new(),
    };
    let mut pairs = Vec::with_capacity(applied.len());
    for &index in &applied {
        let line = line_number(&chars, records[index].orig_start);
        let (before, after) = match mode {
            Mode::Isolated => (source.to_string(), apply(source, &chars, &pick(None, Some(index)))?),
            Mode::LeaveOneOut => (apply(source, &chars, &pick(Some(index), None))?, everything.clone()),
        };
        pairs.push(RunPair {
            index,
            before: line_of(&before, line)?,
            after: line_of(&after, line)?,
        });
    }
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(start: usize, end: usize, chosen: &str) -> RunRecord {
        RunRecord {
            chosen: Some(chosen.to_string()),
            orig_start: start,
            orig_end: end,
            ..RunRecord::new(String::new())
        }
    }

    #[test]
    fn records_rebuild_the_output() {
        let records = [record(0, 6, "今日は"), record(12, 18, "明日"), record(19, 23, "晴れ")];
        assert_eq!(
            apply_records("kyouha ame. ashita hare", &records),
            Ok("今日は ame. 明日 晴れ".to_string())
        );
    }

    #[test]
    fn overlapping_records_do_not_fit() {
        let records = [record(0, 4, "x"), record(2, 6, "y")];
        assert_eq!(apply_records("abcdef", &records), Err(RecordMismatch));
        assert_eq!(apply_records("abc", &[record(1, 9, "x")]), Err(RecordMismatch));
    }

    #[test]
    fn a_run_that_starts_outside_the_text_does_not_fit() {
        assert_eq!(apply_records("abc", &[record(7, 9, "x")]), Err(RecordMismatch));
        // 終わりが始まりより前の壊れた記録も、始まりが文の外なら合わない
        assert_eq!(apply_records("abc", &[record(7, 1, "x")]), Err(RecordMismatch));
        assert_eq!(apply_records("abc", &[record(3, 3, "x")]), Ok("abcx".to_string()));
    }

    #[test]
    fn windows_follow_the_comma_given_back_to_the_next_run() {
        // 前の並びを戻すと、次の並びが手前の "," を「、」にする（記録の punct_before は空のまま）
        let second = RunRecord {
            absorb: [1, 0],
            ..record(8, 11, "雨")
        };
        let (text, windows) = apply_records_with_windows("kyouha, ame", &[second]).expect("当たる");
        assert_eq!(text, "kyouha、雨");
        assert_eq!(windows, [Span::new(6, 8)]);
    }
}
