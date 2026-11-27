//! 修正前と修正後を左右に並べて見せるための、表示用のモデル（Python に対応する実装はない）。
//!
//! # 単位
//! - 行番号（`left_line` / `right_line`）は 1 始まり
//! - 行の中の範囲（`CharRange`）は、その行の先頭からの「文字（Unicode スカラー値）の番号」で `[start, end)`。
//!   JavaScript の文字列の添字（UTF-16）とは、絵文字などで食い違う。
//!   TypeScript 側では `Array.from(line)` で文字の配列にしてから切り出すこと
//!
//! # 決まり
//! - 行は CRLF / LF / CR で区切る。改行そのものは行の中身に含めず、改行の種類の違いは差分として扱わない。
//!   末尾の改行の後ろに、空の行は作らない。末尾の改行の有無だけが違うときは、行には出さず、
//!   `trailing_newline_changed` で知らせる
//! - 行の対応づけは、行を1つの要素とした difflib と同じ比べ方で求める。置き換えになった区間は、
//!   上から順に1行ずつ組にして `Changed` にし、余った行を `Removed` / `Added` にする
//! - `Changed` の `left_ranges` と `right_ranges` は、同じ番号どうしが組になっている（同じ長さ）。
//!   行の中の挿入だけ・削除だけのところは、反対側に長さ 0 の範囲（`start == end`）を置く。
//!   これは「ここに文字が入った／ここから文字が消えた」位置の印で、UI ではカーソル幅の印を描く想定
//! - 並べた行数（`total_lines`）が `COLLAPSE_MIN_TOTAL_LINES` を超えたら、変更のある行と、
//!   その前後 `CONTEXT_LINES` 行だけを残す。隠した行の並びは、行数つきの `Collapsed` 1つにまとめる

use serde::{Deserialize, Serialize};

use crate::difflib::{opcodes, Opcode, Tag};
use crate::edits::diff_spans;
use crate::pytext::to_chars;

/// 並べた行数がこの数を超えたら、変更のない行をたたむ。
pub const COLLAPSE_MIN_TOTAL_LINES: usize = 20;
/// たたむときに、変更のある行の前後に残す行数。
pub const CONTEXT_LINES: usize = 1;

/// 行の中の範囲 `[start, end)`。単位は文字（Unicode スカラー値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharRange {
    pub start: usize,
    pub end: usize,
}

/// 左右に並べた1行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffRow {
    /// 左右で同じ行
    Unchanged {
        left_line: usize,
        right_line: usize,
        text: String,
    },
    /// 左右で中身が違う行。`left_ranges` は `left` の中の、`right_ranges` は `right` の中の、違っている範囲。
    /// 2つは同じ長さで、同じ番号どうしが組。長さ 0 の範囲は、反対側で挿入・削除が起きた位置の印
    Changed {
        left_line: usize,
        right_line: usize,
        left: String,
        right: String,
        left_ranges: Vec<CharRange>,
        right_ranges: Vec<CharRange>,
    },
    /// 修正前にだけある行
    Removed { left_line: usize, text: String },
    /// 修正後にだけある行
    Added { right_line: usize, text: String },
    /// たたんだ行（変更のない行が `lines` 行つづいている）
    Collapsed { lines: usize },
}

impl DiffRow {
    fn is_unchanged(&self) -> bool {
        matches!(self, DiffRow::Unchanged { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideBySideDiff {
    pub rows: Vec<DiffRow>,
    /// たたむ前の、並べた行数
    pub total_lines: usize,
    /// 変更のない行をたたんだか（`total_lines` が `COLLAPSE_MIN_TOTAL_LINES` を超えたか）
    pub collapsed: bool,
    /// 末尾の改行の有無が、左右で違うか（改行の種類の違いは数えない）。行の一覧には出ない
    pub trailing_newline_changed: bool,
}

/// CRLF / LF / CR で行に分ける（改行は含めない）。
fn split_lines(text: &str) -> Vec<Vec<char>> {
    let chars = to_chars(text);
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '\n' && chars[index] != '\r' {
            index += 1;
            continue;
        }
        lines.push(chars[start..index].to_vec());
        let is_crlf = chars[index] == '\r' && chars.get(index + 1) == Some(&'\n');
        index += if is_crlf { 2 } else { 1 };
        start = index;
    }
    if start < chars.len() {
        lines.push(chars[start..].to_vec());
    }
    lines
}

fn ends_with_line_break(text: &str) -> bool {
    text.ends_with('\n') || text.ends_with('\r')
}

fn text_of(line: &[char]) -> String {
    line.iter().collect()
}

fn changed_row(left_index: usize, right_index: usize, left: &[char], right: &[char]) -> DiffRow {
    let spans = diff_spans(left, right);
    let ranges = |pick: fn(&(crate::text::Span, crate::text::Span)) -> crate::text::Span| -> Vec<CharRange> {
        spans
            .iter()
            .map(pick)
            .map(|span| CharRange {
                start: span.start,
                end: span.end,
            })
            .collect()
    };
    DiffRow::Changed {
        left_line: left_index + 1,
        right_line: right_index + 1,
        left: text_of(left),
        right: text_of(right),
        left_ranges: ranges(|pair| pair.0),
        right_ranges: ranges(|pair| pair.1),
    }
}

/// 行の対応づけ1つ（difflib の操作）を、表示用の行にする。
fn rows_for(op: &Opcode, left: &[Vec<char>], right: &[Vec<char>], rows: &mut Vec<DiffRow>) {
    let paired = if op.tag == Tag::Insert || op.tag == Tag::Delete {
        0
    } else {
        (op.i2 - op.i1).min(op.j2 - op.j1)
    };
    for offset in 0..paired {
        let (i, j) = (op.i1 + offset, op.j1 + offset);
        rows.push(match op.tag {
            Tag::Equal => DiffRow::Unchanged {
                left_line: i + 1,
                right_line: j + 1,
                text: text_of(&left[i]),
            },
            _ => changed_row(i, j, &left[i], &right[j]),
        });
    }
    for (i, line) in left.iter().enumerate().take(op.i2).skip(op.i1 + paired) {
        rows.push(DiffRow::Removed {
            left_line: i + 1,
            text: text_of(line),
        });
    }
    for (j, line) in right.iter().enumerate().take(op.j2).skip(op.j1 + paired) {
        rows.push(DiffRow::Added {
            right_line: j + 1,
            text: text_of(line),
        });
    }
}

/// 変更のある行と、その前後 `CONTEXT_LINES` 行だけを残す。隠した行の並びは `Collapsed` にまとめる。
fn collapse(rows: Vec<DiffRow>) -> Vec<DiffRow> {
    let changed: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| !row.is_unchanged())
        .map(|(index, _)| index)
        .collect();
    let is_visible = |index: usize| {
        let first = changed.partition_point(|&position| position + CONTEXT_LINES < index);
        changed
            .get(first)
            .is_some_and(|&position| position <= index + CONTEXT_LINES)
    };
    let mut collapsed = Vec::new();
    let mut hidden = 0;
    for (index, row) in rows.into_iter().enumerate() {
        if is_visible(index) {
            if hidden > 0 {
                collapsed.push(DiffRow::Collapsed { lines: hidden });
                hidden = 0;
            }
            collapsed.push(row);
        } else {
            hidden += 1;
        }
    }
    if hidden > 0 {
        collapsed.push(DiffRow::Collapsed { lines: hidden });
    }
    collapsed
}

/// 修正前（`original`）と修正後（`fixed`）を、左右に並べる行の一覧にする。
pub fn side_by_side(original: &str, fixed: &str) -> SideBySideDiff {
    let (left, right) = (split_lines(original), split_lines(fixed));
    let mut rows = Vec::new();
    for op in opcodes(&left, &right) {
        rows_for(&op, &left, &right, &mut rows);
    }
    let total_lines = rows.len();
    let collapsed = total_lines > COLLAPSE_MIN_TOTAL_LINES;
    SideBySideDiff {
        rows: if collapsed { collapse(rows) } else { rows },
        total_lines,
        collapsed,
        trailing_newline_changed: ends_with_line_break(original) != ends_with_line_break(fixed),
    }
}
