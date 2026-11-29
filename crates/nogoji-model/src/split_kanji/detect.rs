//! 確かめる漢字の並びを探す（Python の試作 `sk-probe/skcommon.py` の `detect(sub="run")` と同じ決まり）。
//!
//! 漢字が続くかぎり取った並び（前後が漢字でない）のうち、長さが `MIN_RUN_CHARS`〜`MAX_RUN_CHARS` 字で、
//! 次のどちらかに当たるもの。並びは全体を1つとして確かめる（中の語の組み合わせには分けない）。
//! - 並びに重なる形態素（並びの外にはみ出す分は切り落とす）が2つ以上あり、切り落とした後で1字のものがある
//! - 並びに重なる形態素に、辞書にない語（Sudachi の未知語）がある
//!
//! 試作との違い: コードや URL の中（`nogoji_core::protected_spans`）に重なる並びは確かめない（ほかの段階1 の確認と同じ）。

use nogoji_core::{is_kanji, overlaps_any, protected_spans, Morpheme, Span};

/// 確かめる並びの長さの下限と上限（字数。Python の `MIN_RUN` / `MAX_RUN`）
pub const MIN_RUN_CHARS: usize = 2;
pub const MAX_RUN_CHARS: usize = 8;

/// 漢字が続くかぎり取った並び（位置の順）。
fn kanji_runs(chars: &[char]) -> Vec<Span> {
    let mut runs = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if !is_kanji(chars[position]) {
            position += 1;
            continue;
        }
        let end = (position..chars.len())
            .find(|&i| !is_kanji(chars[i]))
            .unwrap_or(chars.len());
        runs.push(Span::new(position, end));
        position = end;
    }
    runs
}

/// 並び `run` が、1字ずつに割れた漢字の跡に見えるか（`tokens` は文全体の形態素と、辞書にない語か）。
fn looks_split(run: Span, tokens: &[(Morpheme, bool)]) -> bool {
    let pieces: Vec<(usize, bool)> = tokens
        .iter()
        .filter(|(m, _)| m.start < run.end && run.start < m.end)
        .map(|(m, unknown)| (m.end.min(run.end) - m.start.max(run.start), *unknown))
        .collect();
    let has_single = pieces.iter().any(|(length, _)| *length == 1);
    let has_unknown = pieces.iter().any(|(_, unknown)| *unknown);
    (pieces.len() >= 2 && has_single) || has_unknown
}

/// 確かめる漢字の並び（位置の順。位置は `text` の文字の番号）。`tokens` は `text` 全体の形態素と、辞書にない語か。
pub fn split_kanji_spans(text: &str, tokens: &[(Morpheme, bool)]) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let protected = protected_spans(text);
    kanji_runs(&chars)
        .into_iter()
        .filter(|run| (MIN_RUN_CHARS..=MAX_RUN_CHARS).contains(&(run.end - run.start)))
        .filter(|run| !overlaps_any(*run, &protected))
        .filter(|run| looks_split(*run, tokens))
        .collect()
}
