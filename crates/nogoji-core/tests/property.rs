//! 乱数で作った入力で、どんな入力でも成り立つはずの性質を確かめる（種は固定なので、毎回同じ入力になる）。

use nogoji_core::difflib::{opcodes, Tag};
use nogoji_core::{
    apply_edits, changes, filter_edits, final_output, normalize_output, protected_spans, side_by_side, split_pieces,
    DiffRow, FilterOptions, ReadingError, SideBySideDiff, SplitMode, Strictness,
};

const SEED: u64 = 0x6e6f_676f_6a69;
const CASES: usize = 1500;
const MAX_FRAGMENTS: u64 = 24;
const FRAGMENTS: [&str; 40] = [
    "あ",
    "いう",
    "が",
    "ー",
    "カタカナ",
    "漢字",
    "々",
    "東京",
    "abc",
    "Z",
    "9",
    "１",
    "。",
    "！",
    "？",
    "!",
    "?",
    "、",
    ".",
    "「",
    "」",
    "(",
    ")",
    "\"",
    "'",
    "`",
    "```",
    "https://example.com/p?q=1",
    "http://",
    " ",
    "\u{3000}",
    "\t",
    "\n",
    "\r\n",
    "\r",
    "😀",
    "👍🏽",
    "\u{1c}",
    "\u{85}",
    "か\u{3099}",
];

/// SplitMix64（依存を増やさないための、小さな擬似乱数）。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn text(&mut self) -> String {
        let count = self.below(MAX_FRAGMENTS + 1);
        (0..count)
            .map(|_| FRAGMENTS[self.below(FRAGMENTS.len() as u64) as usize])
            .collect()
    }

    /// text を少しだけ変えた文字列（モデルの出力に見立てる）。
    fn mutated(&mut self, text: &str) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for _ in 0..=self.below(3) {
            let position = self.below(chars.len() as u64 + 1) as usize;
            let removed = (self.below(3) as usize).min(chars.len() - position);
            let inserted: Vec<char> = FRAGMENTS[self.below(FRAGMENTS.len() as u64) as usize].chars().collect();
            chars.splice(position..position + removed, inserted);
        }
        chars.into_iter().collect()
    }
}

fn pairs() -> Vec<(String, String)> {
    let mut rng = Rng(SEED);
    (0..CASES)
        .map(|index| {
            let text = rng.text();
            let other = if index % 4 == 0 { rng.text() } else { rng.mutated(&text) };
            (text, other)
        })
        .collect()
}

#[test]
fn joined_pieces_reproduce_the_input_in_every_mode() {
    for (text, _) in pairs() {
        for mode in [SplitMode::None, SplitMode::Lines, SplitMode::Sentences] {
            let pieces = split_pieces(&text, mode);
            let joined: String = pieces.iter().map(|piece| piece.text.as_str()).collect();
            assert_eq!(joined, text, "{mode:?}");
            let has_empty_piece = pieces.iter().any(|piece| piece.text.is_empty());
            assert!(mode == SplitMode::None || !has_empty_piece, "空の断片: {text:?}");
        }
    }
}

#[test]
fn sent_pieces_never_contain_a_line_break() {
    for (text, _) in pairs() {
        for mode in [SplitMode::Lines, SplitMode::Sentences] {
            let sent = split_pieces(&text, mode).into_iter().filter(|piece| piece.send);
            assert!(
                sent.into_iter().all(|piece| !piece.text.contains(['\n', '\r'])),
                "{text:?}"
            );
        }
    }
}

#[test]
fn protected_spans_stay_inside_the_text() {
    for (text, _) in pairs() {
        let length = text.chars().count();
        assert!(
            protected_spans(&text)
                .iter()
                .all(|span| span.start < span.end && span.end <= length),
            "{text:?}"
        );
    }
}

#[test]
fn applying_all_changes_gives_the_other_text() {
    for (before, after) in pairs() {
        let edits = changes(&before, &after);
        assert_eq!(apply_edits(&before, &edits).as_deref(), Ok(after.as_str()));
        assert!(
            edits.windows(2).all(|pair| pair[0].end <= pair[1].start),
            "変更は位置の順で、重ならない"
        );
    }
}

#[test]
fn opcodes_cover_both_sequences_without_gaps() {
    for (before, after) in pairs() {
        let (a, b): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
        let (mut i, mut j) = (0, 0);
        for op in opcodes(&a, &b) {
            assert_eq!((op.i1, op.j1), (i, j));
            assert!(op.tag != Tag::Equal || a[op.i1..op.i2] == b[op.j1..op.j2]);
            (i, j) = (op.i2, op.j2);
        }
        assert_eq!((i, j), (a.len(), b.len()));
    }
}

#[test]
fn filter_never_fails_and_only_applies_kept_edits() {
    let reading = |text: &str| -> Result<String, ReadingError> {
        if text.contains('😀') {
            return Err(ReadingError::new("読めない"));
        }
        Ok(text.replace("漢字", "カンジ"))
    };
    let strict = FilterOptions {
        max_edit_chars: 2,
        strictness: Strictness::Strict(&reading),
    };
    for (text, output) in pairs() {
        for options in [FilterOptions::default(), strict] {
            let normalized = normalize_output(&text, &output);
            let result = filter_edits(&text, &normalized, &options).expect("filter_edits");
            assert_eq!(apply_edits(&text, &result.kept).as_deref(), Ok(result.text.as_str()));
            let total = result.kept.len() + result.reverted.len();
            assert_eq!(total, changes(&text, &normalized).len());
            assert!(final_output(&text, &output, &options).is_ok());
        }
    }
}

#[test]
fn output_identical_to_the_input_is_never_changed() {
    for (text, _) in pairs() {
        let outcome = final_output(&text, &text, &FilterOptions::default()).expect("final_output");
        assert!(outcome.kept.is_empty() && outcome.reverted.is_empty());
        assert!(
            outcome.text == text || outcome.text.is_empty(),
            "{text:?} → {:?}",
            outcome.text
        );
    }
}

fn left_and_right(diff: &SideBySideDiff) -> (Vec<String>, Vec<String>) {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for row in &diff.rows {
        match row {
            DiffRow::Unchanged { text, .. } => {
                left.push(text.clone());
                right.push(text.clone());
            }
            DiffRow::Changed {
                left: before,
                right: after,
                ..
            } => {
                left.push(before.clone());
                right.push(after.clone());
            }
            DiffRow::Removed { text, .. } => left.push(text.clone()),
            DiffRow::Added { text, .. } => right.push(text.clone()),
            DiffRow::Collapsed { .. } => {}
        }
    }
    (left, right)
}

fn lines(text: &str) -> Vec<String> {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = unified.strip_suffix('\n').unwrap_or(&unified);
    if unified.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\n').map(str::to_string).collect()
    }
}

#[test]
fn side_by_side_rows_reproduce_both_texts_and_ranges_are_valid() {
    for (before, after) in pairs() {
        let diff = side_by_side(&before, &after);
        if !diff.collapsed {
            assert_eq!(
                left_and_right(&diff),
                (lines(&before), lines(&after)),
                "{before:?} / {after:?}"
            );
        }
        for row in &diff.rows {
            let DiffRow::Changed {
                left,
                right,
                left_ranges,
                right_ranges,
                ..
            } = row
            else {
                continue;
            };
            assert_ne!(left, right);
            // 範囲は左右で組になっている。片側が空（挿入・削除の位置の印）でも、両側が空にはならない
            assert_eq!(left_ranges.len(), right_ranges.len());
            assert!(left_ranges
                .iter()
                .zip(right_ranges)
                .all(|(l, r)| l.start < l.end || r.start < r.end));
            for (text, ranges) in [(left, left_ranges), (right, right_ranges)] {
                let length = text.chars().count();
                assert!(ranges
                    .iter()
                    .all(|range| range.start <= range.end && range.end <= length));
            }
        }
        let ends_with_break = |text: &str| text.ends_with('\n') || text.ends_with('\r');
        assert_eq!(
            diff.trailing_newline_changed,
            ends_with_break(&before) != ends_with_break(&after),
            "{before:?} / {after:?}"
        );
    }
}
