//! 記録から、別の閾値での出力を作り直す（Python の `romaji_full_eval.materialize`。`fix` と同じ置き換え）。
//!
//! アプリは使わない（評価で閾値を変えて数え直すための関数）。Python と同じ結果になることを記録で確かめる。
//!
//! - 手前の "," の置き換え（punct_before）は、記録の値ではなく元の文から求め直す（記録の値は、前の並びがその ","
//!   を先に置き換えたかどうかで変わる）。前の並びの後ろの置き換え（punct）と同じ "," に重なるときは、前のほうを使う
//! - 守りの記録（guard）は、閾値で残るほかの並びが同じ行にあるときだけ当てる
//! - 大文字の語がくっついた語の記録（multi_caps）は、閾値が `MULTI_CAPS_MIN_MARGIN` より小さくても、その下限で判断する
//! - 記録の respell（並びの直前の記号の名前の正しい表記）は、並びを直すときだけ名前に当てる
//! - 判定役が veto した記録（judge の verdict が veto）は、どの閾値でも当てない（判定のない記録は判定なしで当てる）

use std::collections::BTreeSet;

use nogoji_core::{apply_edits, Edit};

use super::chars::to_chars;
use super::error::RomajiFullError;
use super::judge::Verdict;
use super::record::RunRecord;
use super::rules::run_threshold;
use super::spacing::{punctuation_before, respelled_name};

/// 記録（`fix` の閾値で作ったもの）から、閾値 `threshold` での出力を作り直す。
pub fn materialize(source: &str, records: &[RunRecord], threshold: f64) -> Result<String, RomajiFullError> {
    let chars = to_chars(source);
    let mut records: Vec<&RunRecord> = records.iter().collect();
    records.sort_by_key(|r| r.orig_start);
    let accepted = |r: &RunRecord| {
        r.best.is_some()
            && r.margin
                .is_some_and(|margin| margin >= run_threshold(threshold, r.multi_caps))
            && r.judge.map_or(true, |judge| judge.verdict != Verdict::Veto)
    };
    let guarded = |r: &RunRecord| r.guard == Some(true);
    let converted_lines: BTreeSet<usize> = records
        .iter()
        .filter(|r| !guarded(r) && accepted(r))
        .map(|r| r.line)
        .collect();
    let mut edits: Vec<Edit> = Vec::new();
    for record in records {
        let Some(best) = record.best.as_deref() else {
            continue;
        };
        if !accepted(record) || (guarded(record) && !converted_lines.contains(&record.line)) {
            continue;
        }
        let edit = record_edit(&chars, record, best)?;
        edits.push(without_overlap(&edits, edit));
    }
    Ok(apply_edits(source, &edits)?)
}

/// 記録1つの置き換え（元の文の位置）。`best` は当てる文字列（判定役は記録の chosen を渡す）。
pub(super) fn record_edit(chars: &[char], record: &RunRecord, best: &str) -> Result<Edit, RomajiFullError> {
    let [left, right] = record.absorb;
    let before = punctuation_before(chars, record.orig_start, best, left);
    let respell = respelled_name(
        chars,
        record.orig_start,
        record.respell.as_deref().unwrap_or_default(),
        left,
        before,
    );
    let shift = left + before.chars().count() + respell.chars().count();
    let end = record.orig_end + right + record.punct.chars().count();
    let start = record
        .orig_start
        .checked_sub(shift)
        .ok_or(RomajiFullError::NegativePosition {
            position: record.orig_start,
            shift: isize::try_from(shift).unwrap_or(isize::MAX),
        })?;
    Ok(Edit::new(
        start,
        end,
        format!("{respell}{before}{best}{}", record.punct),
    ))
}

/// 前の置き換えと重なる頭を切る（前の並びの後ろの "," を、次の並びの手前の "," としても置き換えないように）。
fn without_overlap(edits: &[Edit], edit: Edit) -> Edit {
    match edits.last() {
        Some(last) if edit.start < last.end => {
            let cut = last.end - edit.start;
            let text: String = edit.replacement.chars().skip(cut).collect();
            Edit::new(edit.start + cut, edit.end, text)
        }
        _ => edit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_that_starts_before_the_text_is_an_error() {
        let record = RunRecord {
            best: Some("今日は".to_string()),
            margin: Some(10.0),
            absorb: [1, 0],
            orig_start: 0,
            orig_end: 6,
            ..RunRecord::new("kyouha".to_string())
        };
        let found = materialize("kyouha", &[record], 4.0);
        assert!(
            matches!(found, Err(RomajiFullError::NegativePosition { .. })),
            "{found:?}"
        );
    }
}
