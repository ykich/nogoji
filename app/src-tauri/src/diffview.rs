//! The proofread result as the window shows it. Pure: no OS access.
//!
//! `nogoji_core::side_by_side` counts positions in Unicode scalar values;
//! the webview slices strings in UTF-16 code units. The conversion happens
//! here, once, so the TypeScript side only ever sees UTF-16 ranges.
//!
//! Deliberately not `Debug` outside tests: the rows hold the user's text.

use nogoji_core::{side_by_side, CharRange, DiffRow, SideBySideDiff};
use serde::Serialize;

/// Listed line numbers in a note; the rest are counted.
const MAX_LISTED_LINES: usize = 5;
const LINE_SEPARATOR: &str = "・";
const MIN_LINES_FOR_NUMBERS: usize = 2;
pub const NOTE_TRAILING_NEWLINE: &str = "最後の改行が変わります";

/// `[start, end)` in UTF-16 code units of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Utf16Range {
    pub start: usize,
    pub end: usize,
}

/// One row of the side-by-side view. Mirrors `DiffRow` in ipc.ts.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewRow {
    Unchanged {
        left_line: usize,
        right_line: usize,
        text: String,
    },
    /// `left_ranges[i]` and `right_ranges[i]` belong together. An empty range
    /// marks where the other side inserted or deleted.
    Changed {
        left_line: usize,
        right_line: usize,
        left: String,
        right: String,
        left_ranges: Vec<Utf16Range>,
        right_ranges: Vec<Utf16Range>,
    },
    Removed {
        left_line: usize,
        text: String,
    },
    Added {
        right_line: usize,
        text: String,
    },
    /// `lines` unchanged lines are hidden here.
    Collapsed {
        lines: usize,
    },
}

/// Why the model left a line as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnproofreadReason {
    TooLong,
    EmptyOutput,
}

/// A line (1-based) the model did not proofread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unproofread {
    pub line: usize,
    pub reason: UnproofreadReason,
}

/// What the window shows for one result.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Debug))]
pub struct DiffView {
    pub rows: Vec<ViewRow>,
    /// Short Japanese notes shown under the diff (never text content).
    pub notes: Vec<String>,
    /// Show `left_line` / `right_line` (only for texts of two lines or more).
    pub line_numbers: bool,
}

/// Line numbers help only when there is more than one line.
pub fn shows_line_numbers(total_lines: usize) -> bool {
    total_lines >= MIN_LINES_FOR_NUMBERS
}

/// The view plus whether there is anything to apply.
#[cfg_attr(test, derive(Debug))]
pub struct Prepared {
    /// False means 「修正なし」: nothing visible would change, so nothing is pasted.
    pub changed: bool,
    pub view: DiffView,
}

/// UTF-16 offset of the `scalar_index`-th character of `line`. Indexes past
/// the end map to the end.
pub fn utf16_offset(line: &str, scalar_index: usize) -> usize {
    line.chars().take(scalar_index).map(char::len_utf16).sum()
}

pub fn to_utf16(line: &str, range: CharRange) -> Utf16Range {
    Utf16Range {
        start: utf16_offset(line, range.start),
        end: utf16_offset(line, range.end),
    }
}

/// Converts ranges that come in order (as `side_by_side` gives them) in one
/// pass over the line. A range that starts before the previous one is
/// converted from the line start instead.
fn ranges_to_utf16(line: &str, ranges: &[CharRange]) -> Vec<Utf16Range> {
    let mut cursor = Cursor::new(line);
    ranges
        .iter()
        .map(|range| {
            if range.start < cursor.scalar {
                return to_utf16(line, *range);
            }
            let start = cursor.advance_to(range.start);
            let end = cursor.advance_to(range.end.max(range.start));
            Utf16Range { start, end }
        })
        .collect()
}

/// Walks a line once, keeping the scalar and UTF-16 positions together.
struct Cursor<'a> {
    chars: std::str::Chars<'a>,
    scalar: usize,
    utf16: usize,
}

impl<'a> Cursor<'a> {
    fn new(line: &'a str) -> Self {
        Self {
            chars: line.chars(),
            scalar: 0,
            utf16: 0,
        }
    }

    /// Moves to `scalar` (or the line end) and returns the UTF-16 offset.
    fn advance_to(&mut self, scalar: usize) -> usize {
        while self.scalar < scalar {
            let Some(ch) = self.chars.next() else {
                break;
            };
            self.scalar += 1;
            self.utf16 += ch.len_utf16();
        }
        self.utf16
    }
}

fn to_view_row(row: DiffRow) -> ViewRow {
    match row {
        DiffRow::Unchanged {
            left_line,
            right_line,
            text,
        } => ViewRow::Unchanged {
            left_line,
            right_line,
            text,
        },
        DiffRow::Changed {
            left_line,
            right_line,
            left,
            right,
            left_ranges,
            right_ranges,
        } => ViewRow::Changed {
            left_line,
            right_line,
            left_ranges: ranges_to_utf16(&left, &left_ranges),
            right_ranges: ranges_to_utf16(&right, &right_ranges),
            left,
            right,
        },
        DiffRow::Removed { left_line, text } => ViewRow::Removed { left_line, text },
        DiffRow::Added { right_line, text } => ViewRow::Added { right_line, text },
        DiffRow::Collapsed { lines } => ViewRow::Collapsed { lines },
    }
}

/// The README rule: a changed, removed or added row, or a different final
/// newline. Identical long texts collapse to one row, so `rows.is_empty()`
/// would be wrong.
pub fn has_changes(diff: &SideBySideDiff) -> bool {
    diff.trailing_newline_changed
        || diff.rows.iter().any(|row| {
            matches!(
                row,
                DiffRow::Changed { .. } | DiffRow::Removed { .. } | DiffRow::Added { .. }
            )
        })
}

/// Builds the view of `original` -> `fixed`.
pub fn prepare(original: &str, fixed: &str, unproofread: &[Unproofread]) -> Prepared {
    let diff = side_by_side(original, fixed);
    let changed = has_changes(&diff);
    let mut notes = Vec::new();
    if diff.trailing_newline_changed {
        notes.push(NOTE_TRAILING_NEWLINE.to_owned());
    }
    notes.extend(unproofread_notes(unproofread));
    Prepared {
        changed,
        view: DiffView {
            line_numbers: shows_line_numbers(diff.total_lines),
            rows: diff.rows.into_iter().map(to_view_row).collect(),
            notes,
        },
    }
}

/// One note per reason, e.g. 「長すぎて修正していない行があります（3・7 行目）」.
pub fn unproofread_notes(unproofread: &[Unproofread]) -> Vec<String> {
    [
        (
            UnproofreadReason::TooLong,
            "長すぎて修正していない行があります",
        ),
        (
            UnproofreadReason::EmptyOutput,
            "修正できなかった行があります",
        ),
    ]
    .into_iter()
    .filter_map(|(reason, lead)| {
        let lines: Vec<usize> = unproofread
            .iter()
            .filter(|skipped| skipped.reason == reason)
            .map(|skipped| skipped.line)
            .collect();
        (!lines.is_empty()).then(|| format!("{lead}（{}）", describe_lines(&lines)))
    })
    .collect()
}

/// 「3・7 行目」, or 「1・2・3・4・5 行目、ほか 3 行」 for many lines.
fn describe_lines(lines: &[usize]) -> String {
    let listed: Vec<String> = lines
        .iter()
        .take(MAX_LISTED_LINES)
        .map(usize::to_string)
        .collect();
    let rest = lines.len().saturating_sub(MAX_LISTED_LINES);
    let mut text = format!("{} 行目", listed.join(LINE_SEPARATOR));
    if rest > 0 {
        text.push_str(&format!("、ほか {rest} 行"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILY: &str = "👨\u{200D}👩\u{200D}👧";

    fn range(start: usize, end: usize) -> CharRange {
        CharRange { start, end }
    }

    fn utf16(start: usize, end: usize) -> Utf16Range {
        Utf16Range { start, end }
    }

    #[test]
    fn ascii_and_kana_offsets_are_unchanged() {
        assert_eq!(utf16_offset("abc", 2), 2);
        assert_eq!(utf16_offset("いつも", 3), 3);
    }

    #[test]
    fn a_surrogate_pair_counts_twice() {
        assert_eq!(utf16_offset("😀あ", 1), 2);
        assert_eq!(to_utf16("😀あ", range(1, 2)), utf16(2, 3));
    }

    #[test]
    fn a_zwj_sequence_counts_each_scalar() {
        // 👨 ZWJ 👩 ZWJ 👧 = 5 scalars = 2 + 1 + 2 + 1 + 2 code units.
        assert_eq!(utf16_offset(FAMILY, 5), 8);
        assert_eq!(to_utf16(&format!("{FAMILY}x"), range(5, 6)), utf16(8, 9));
    }

    #[test]
    fn empty_ranges_keep_their_position() {
        assert_eq!(to_utf16("😀ab", range(0, 0)), utf16(0, 0));
        assert_eq!(to_utf16("😀ab", range(1, 1)), utf16(2, 2));
        assert_eq!(to_utf16("😀ab", range(3, 3)), utf16(4, 4));
    }

    #[test]
    fn several_ranges_on_one_line_are_converted_in_order() {
        let line = "a😀b👨\u{200D}👩c";
        let ranges = [
            range(0, 1),
            range(1, 1),
            range(2, 3),
            range(3, 6),
            range(7, 7),
        ];
        assert_eq!(
            ranges_to_utf16(line, &ranges),
            [
                utf16(0, 1),
                utf16(1, 1),
                utf16(3, 4),
                utf16(4, 9),
                utf16(10, 10)
            ]
        );
    }

    #[test]
    fn line_numbers_only_for_two_lines_or_more() {
        assert!(!shows_line_numbers(1));
        assert!(shows_line_numbers(2));
        assert!(!prepare("いtも", "いつも", &[]).view.line_numbers);
        assert!(prepare("a\nいtも", "a\nいつも", &[]).view.line_numbers);
    }

    #[test]
    fn indexes_past_the_end_clamp_to_the_end() {
        assert_eq!(utf16_offset("😀", 9), 2);
    }

    #[test]
    fn changed_rows_carry_utf16_ranges() {
        let prepared = prepare("😀いtも", "😀いつも", &[]);
        assert!(prepared.changed);
        assert_eq!(
            prepared.view.rows,
            [ViewRow::Changed {
                left_line: 1,
                right_line: 1,
                left: "😀いtも".to_owned(),
                right: "😀いつも".to_owned(),
                left_ranges: vec![utf16(3, 4)],
                right_ranges: vec![utf16(3, 4)],
            }]
        );
        assert!(prepared.view.notes.is_empty());
    }

    #[test]
    fn an_insertion_gets_an_empty_range_on_the_left() {
        let prepared = prepare("ab", "abc", &[]);
        let ViewRow::Changed {
            left_ranges,
            right_ranges,
            ..
        } = &prepared.view.rows[0]
        else {
            panic!("expected a changed row");
        };
        assert_eq!(left_ranges, &[utf16(2, 2)]);
        assert_eq!(right_ranges, &[utf16(2, 3)]);
    }

    #[test]
    fn removed_added_and_unchanged_rows_pass_through() {
        let prepared = prepare("a\nb\nc", "a\nc\nd", &[]);
        assert!(prepared.changed);
        assert!(prepared.view.rows.contains(&ViewRow::Unchanged {
            left_line: 1,
            right_line: 1,
            text: "a".to_owned()
        }));
        assert!(prepared.view.rows.contains(&ViewRow::Removed {
            left_line: 2,
            text: "b".to_owned()
        }));
        assert!(prepared.view.rows.contains(&ViewRow::Added {
            right_line: 3,
            text: "d".to_owned()
        }));
    }

    #[test]
    fn identical_long_text_is_unchanged_even_though_it_has_a_row() {
        let text = (1..=40)
            .map(|n| format!("{n}行目"))
            .collect::<Vec<_>>()
            .join("\n");
        let prepared = prepare(&text, &text, &[]);
        assert!(!prepared.changed);
        assert_eq!(prepared.view.rows, [ViewRow::Collapsed { lines: 40 }]);
    }

    #[test]
    fn long_text_with_one_change_is_collapsed_around_it() {
        let original = (1..=40)
            .map(|n| format!("{n}行目"))
            .collect::<Vec<_>>()
            .join("\n");
        let fixed = original.replace("20行目", "20行め");
        let rows = prepare(&original, &fixed, &[]).view.rows;
        assert!(rows.contains(&ViewRow::Collapsed { lines: 18 }));
        assert!(rows
            .iter()
            .any(|row| matches!(row, ViewRow::Changed { left_line: 20, .. })));
    }

    #[test]
    fn only_a_trailing_newline_change_is_a_change_with_a_note() {
        let prepared = prepare("文です。", "文です。\n", &[]);
        assert!(prepared.changed);
        assert_eq!(prepared.view.notes, [NOTE_TRAILING_NEWLINE]);
    }

    #[test]
    fn line_ending_style_alone_is_not_a_change() {
        assert!(!prepare("a\r\nb", "a\nb", &[]).changed);
    }

    #[test]
    fn unproofread_lines_are_noted_by_reason() {
        let skipped = [
            Unproofread {
                line: 3,
                reason: UnproofreadReason::TooLong,
            },
            Unproofread {
                line: 5,
                reason: UnproofreadReason::EmptyOutput,
            },
            Unproofread {
                line: 7,
                reason: UnproofreadReason::TooLong,
            },
        ];
        assert_eq!(
            unproofread_notes(&skipped),
            [
                "長すぎて修正していない行があります（3・7 行目）",
                "修正できなかった行があります（5 行目）"
            ]
        );
    }

    #[test]
    fn many_unproofread_lines_are_shortened() {
        let skipped: Vec<Unproofread> = (1..=8)
            .map(|line| Unproofread {
                line,
                reason: UnproofreadReason::TooLong,
            })
            .collect();
        assert_eq!(
            unproofread_notes(&skipped),
            ["長すぎて修正していない行があります（1・2・3・4・5 行目、ほか 3 行）"]
        );
    }

    #[test]
    fn an_unchanged_result_still_reports_unproofread_lines() {
        let skipped = [Unproofread {
            line: 1,
            reason: UnproofreadReason::TooLong,
        }];
        let prepared = prepare("文です。", "文です。", &skipped);
        assert!(!prepared.changed);
        assert_eq!(
            prepared.view.notes,
            ["長すぎて修正していない行があります（1 行目）"]
        );
    }
}
