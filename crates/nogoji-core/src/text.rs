//! 文字列の中の範囲（`Span`）と変更（`Edit`）、漢字の判定。
//!
//! 位置の単位は、すべて「文字（Unicode スカラー値）の番号」。Python の `str` の添字と同じで、
//! UTF-8 のバイト位置でも、JavaScript の文字列の添字（UTF-16）でもない。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 文字の範囲 `[start, end)`。単位は文字（Unicode スカラー値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// 元の文の `[start, end)` を `replacement` に置き換える変更。単位は文字（Unicode スカラー値）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

impl Edit {
    pub fn new(start: usize, end: usize, replacement: impl Into<String>) -> Self {
        Self {
            start,
            end,
            replacement: replacement.into(),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EditError {
    #[error("置き換えの範囲が重なっているか、範囲外: ({start}, {end})（文字数 {length}）")]
    InvalidRange { start: usize, end: usize, length: usize },
}

/// CJK統合漢字・拡張A・互換漢字。拡張B以降（U+20000〜）は漢字として扱わない（Python と同じ）。
const KANJI_RANGES: [(char, char); 3] = [
    ('\u{4e00}', '\u{9fff}'),
    ('\u{3400}', '\u{4dbf}'),
    ('\u{f900}', '\u{faff}'),
];
/// 漢字と同じ働きをする字。「ヶ」は片仮名なので含めない。
const KANJI_EXTRA_CHARS: [char; 2] = ['々', '〆'];

pub fn is_kanji(ch: char) -> bool {
    KANJI_EXTRA_CHARS.contains(&ch) || KANJI_RANGES.iter().any(|&(low, high)| low <= ch && ch <= high)
}

pub fn has_kanji(text: &str) -> bool {
    text.chars().any(is_kanji)
}

pub(crate) fn has_kanji_chars(chars: &[char]) -> bool {
    chars.iter().copied().any(is_kanji)
}

/// `span` が `others` のどれかと重なっているか（隣り合うだけなら重なっていない）。
pub fn overlaps_any(span: Span, others: &[Span]) -> bool {
    others
        .iter()
        .any(|other| span.start < other.end && other.start < span.end)
}

/// 範囲の集まりを、位置で引けるようにしたもの。重なる・隣り合う範囲は1つにまとめ、二分探索で引く。
///
/// 長さ 0 の範囲は、「中にある」（`contains`）には効かない。「接する」（`touches`）と、
/// 内側に挟む「重なる」（`overlaps`、`overlaps_any` と同じ）には効く。保護範囲は長さ 1 以上なので、実際には出てこない。
pub(crate) struct SpanSet {
    /// 長さが 1 以上の範囲をまとめたもの（位置の順、互いに離れている）
    merged: Vec<Span>,
    /// 長さ 0 の範囲の位置（昇順）
    points: Vec<usize>,
}

impl SpanSet {
    pub(crate) fn new(spans: &[Span]) -> Self {
        let mut sorted: Vec<Span> = spans.iter().copied().filter(|span| span.start < span.end).collect();
        sorted.sort();
        let mut merged: Vec<Span> = Vec::with_capacity(sorted.len());
        for span in sorted {
            match merged.last_mut() {
                Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
                _ => merged.push(span),
            }
        }
        let mut points: Vec<usize> = spans
            .iter()
            .filter(|span| span.start >= span.end)
            .map(|span| span.start)
            .collect();
        points.sort_unstable();
        Self { merged, points }
    }

    /// `position` より後ろで終わる、最初のまとめた範囲。
    fn first_ending_after(&self, position: usize) -> Option<&Span> {
        let index = self.merged.partition_point(|span| span.end <= position);
        self.merged.get(index)
    }

    /// `position` の文字が、どれかの範囲の中にあるか（`start <= position < end`）。
    pub(crate) fn contains(&self, position: usize) -> bool {
        self.first_ending_after(position)
            .is_some_and(|span| span.start <= position)
    }

    /// `position` が、どれかの範囲の中か両端にあるか（`start <= position <= end`）。
    pub(crate) fn touches(&self, position: usize) -> bool {
        let index = self.merged.partition_point(|span| span.end < position);
        let in_merged = self.merged.get(index).is_some_and(|span| span.start <= position);
        in_merged || self.points.binary_search(&position).is_ok()
    }

    /// 長さ 1 以上の `span` が、どれかの範囲と重なっているか（隣り合うだけなら重なっていない）。
    pub(crate) fn overlaps(&self, span: Span) -> bool {
        if span.start >= span.end {
            return false;
        }
        let in_merged = self
            .first_ending_after(span.start)
            .is_some_and(|other| other.start < span.end);
        // 長さ 0 の範囲は、`span` の内側（両端を除く）にあれば重なる（`overlaps_any` と同じ）
        let after_start = self.points.partition_point(|&point| point <= span.start);
        in_merged || self.points.get(after_start).is_some_and(|&point| point < span.end)
    }
}

pub(crate) fn apply_edits_chars(chars: &[char], edits: &[Edit]) -> Result<String, EditError> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort();
    let mut result = String::new();
    let mut cursor = 0;
    for edit in sorted {
        if edit.start < cursor || edit.end < edit.start || edit.end > chars.len() {
            return Err(EditError::InvalidRange {
                start: edit.start,
                end: edit.end,
                length: chars.len(),
            });
        }
        result.extend(&chars[cursor..edit.start]);
        result.push_str(&edit.replacement);
        cursor = edit.end;
    }
    result.extend(&chars[cursor..]);
    Ok(result)
}

/// 変更を元の文の位置に当てはめる。それ以外の文字は1字も変えない。
/// 範囲が重なっているか、文の外に出ていれば `EditError`。
pub fn apply_edits(text: &str, edits: &[Edit]) -> Result<String, EditError> {
    apply_edits_chars(&crate::pytext::to_chars(text), edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kanji_includes_iteration_marks_but_not_small_ke_or_extension_b() {
        assert!(is_kanji('漢') && is_kanji('々') && is_kanji('〆') && is_kanji('㐀'));
        assert!(!is_kanji('ヶ') && !is_kanji('𠮷') && !is_kanji('あ') && !is_kanji('A'));
    }

    #[test]
    fn apply_edits_uses_character_positions() {
        let edits = vec![Edit::new(4, 5, "は"), Edit::new(0, 0, "😀")];
        assert_eq!(
            apply_edits("こんにちわ。", &edits).unwrap_or_default(),
            "😀こんにちは。"
        );
    }

    #[test]
    fn apply_edits_rejects_overlap_and_out_of_range() {
        let overlapping = vec![Edit::new(0, 2, "x"), Edit::new(1, 3, "y")];
        assert!(apply_edits("あいうえ", &overlapping).is_err());
        assert!(apply_edits("あ", &[Edit::new(0, 5, "")]).is_err());
        assert!(apply_edits("あ", &[Edit::new(1, 0, "")]).is_err());
    }

    /// SpanSet の答えが、範囲を1つずつ調べた答えと、すべての位置で同じ。
    #[test]
    fn span_set_matches_linear_scan() {
        let spans = [
            Span::new(10, 12),
            Span::new(2, 5),
            Span::new(4, 7),
            Span::new(7, 8),
            Span::new(15, 15),
            Span::new(20, 25),
            Span::new(21, 22),
        ];
        let set = SpanSet::new(&spans);
        for position in 0..30 {
            let contains = spans.iter().any(|s| s.start <= position && position < s.end);
            let touches = spans.iter().any(|s| s.start <= position && position <= s.end);
            assert_eq!(set.contains(position), contains, "contains({position})");
            assert_eq!(set.touches(position), touches, "touches({position})");
            for end in position + 1..31 {
                let span = Span::new(position, end);
                assert_eq!(set.overlaps(span), overlaps_any(span, &spans), "overlaps({span:?})");
            }
        }
    }

    #[test]
    fn overlap_excludes_touching_spans() {
        let others = [Span::new(2, 4)];
        assert!(overlaps_any(Span::new(3, 5), &others));
        assert!(!overlaps_any(Span::new(4, 6), &others) && !overlaps_any(Span::new(0, 2), &others));
    }
}
