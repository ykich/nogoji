//! 触ってはいけない範囲（コードブロック・インラインコード・URL）。
//!
//! Python の `zenz_text.protected_spans` の正規表現3つを、文字の位置で同じ結果になるように書き下したもの。
//!
//! - コードブロック: `` ```.*?``` ``（改行をまたぐ）。閉じていない ``` は範囲にならない
//! - インラインコード: `` `[^`\n]+` ``（`\r` はまたぐ。Python と同じ）
//! - URL: `https?://` のあと、空白と「URL の終わりとみなす文字」の手前まで（1文字以上）
//!
//! 返す並びは Python と同じで、種類ごと（コードブロック → インラインコード → URL）。
//! 位置の順には並べ直さない。種類の違う範囲どうしは重なることがある（コードブロックの中のインラインコードなど）。

use crate::pytext::{is_space, to_chars};
use crate::text::Span;

const CODE_FENCE: [char; 3] = ['`', '`', '`'];
const BACKTICK: char = '`';
const URL_SCHEMES: [&str; 2] = ["https://", "http://"];
/// URL の終わりとみなす文字（ASCII の記号）
const URL_END_ASCII_CHARS: &str = "<>\"')";
/// URL の終わりとみなす文字（日本語・全角の句読点と括弧）。仮名や漢字では切らない
const URL_END_JAPANESE_CHARS: &str = "、。，．！？「」『』（）【】〈〉《》";

fn starts_with(chars: &[char], position: usize, pattern: &[char]) -> bool {
    chars
        .get(position..position + pattern.len())
        .is_some_and(|window| window == pattern)
}

fn code_block_spans(chars: &[char]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut position = 0;
    while position + CODE_FENCE.len() <= chars.len() {
        if !starts_with(chars, position, &CODE_FENCE) {
            position += 1;
            continue;
        }
        let body_start = position + CODE_FENCE.len();
        let Some(close) = (body_start..chars.len()).find(|&index| starts_with(chars, index, &CODE_FENCE)) else {
            break; // これより後ろから始めても、閉じる ``` は見つからない
        };
        spans.push(Span::new(position, close + CODE_FENCE.len()));
        position = close + CODE_FENCE.len();
    }
    spans
}

fn inline_code_spans(chars: &[char]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if chars[position] != BACKTICK {
            position += 1;
            continue;
        }
        let body_start = position + 1;
        let body_end = (body_start..chars.len())
            .find(|&index| chars[index] == BACKTICK || chars[index] == '\n')
            .unwrap_or(chars.len());
        if body_end > body_start && chars.get(body_end) == Some(&BACKTICK) {
            spans.push(Span::new(position, body_end + 1));
            position = body_end + 1;
        } else {
            position += 1;
        }
    }
    spans
}

fn is_url_char(ch: char) -> bool {
    !is_space(ch) && !URL_END_ASCII_CHARS.contains(ch) && !URL_END_JAPANESE_CHARS.contains(ch)
}

/// position から始まる URL の、スキーム（`https://` か `http://`）の文字数。
fn url_scheme_length(chars: &[char], position: usize) -> Option<usize> {
    URL_SCHEMES.iter().find_map(|scheme| {
        let pattern: Vec<char> = scheme.chars().collect();
        starts_with(chars, position, &pattern).then_some(pattern.len())
    })
}

fn url_spans(chars: &[char]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        let body_start = match url_scheme_length(chars, position) {
            Some(length) => position + length,
            None => {
                position += 1;
                continue;
            }
        };
        let body_end = (body_start..chars.len())
            .find(|&index| !is_url_char(chars[index]))
            .unwrap_or(chars.len());
        if body_end > body_start {
            spans.push(Span::new(position, body_end));
            position = body_end;
        } else {
            position += 1;
        }
    }
    spans
}

pub(crate) fn protected_spans_chars(chars: &[char]) -> Vec<Span> {
    let mut spans = code_block_spans(chars);
    spans.extend(inline_code_spans(chars));
    spans.extend(url_spans(chars));
    spans
}

/// コードブロック・インラインコード・URL の範囲。単位は文字（Unicode スカラー値）。
pub fn protected_spans(text: &str) -> Vec<Span> {
    protected_spans_chars(&to_chars(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<(usize, usize)> {
        protected_spans(text)
            .iter()
            .map(|span| (span.start, span.end))
            .collect()
    }

    #[test]
    fn url_stops_at_whitespace_and_japanese_punctuation() {
        assert_eq!(spans("詳細は https://example.com/a?b=1 を見て"), vec![(4, 29)]);
        assert_eq!(spans("https://example.com/x、あとで読む"), vec![(0, 21)]);
        assert_eq!(spans("（http://example.jp/y）"), vec![(1, 20)]);
        assert_eq!(spans("https://example.com/z\u{3000}次"), vec![(0, 21)]);
    }

    #[test]
    fn url_keeps_kana_and_kanji_that_follow_without_a_separator() {
        assert_eq!(spans("http://example.jp/wiki/京都です"), vec![(0, 27)]);
    }

    #[test]
    fn url_needs_at_least_one_character_after_the_scheme() {
        assert_eq!(spans("http:// だけ"), vec![]);
        assert_eq!(spans("httphttps://a"), vec![(4, 13)]);
    }

    #[test]
    fn code_block_spans_lines_and_unclosed_fence_is_not_protected() {
        assert_eq!(spans("前\n```\nlet a = 1;\n```\n後"), vec![(2, 20)]);
        assert_eq!(spans("```\n閉じていない"), vec![]);
        assert_eq!(spans("``````"), vec![(0, 6)]);
    }

    #[test]
    fn inline_code_does_not_cross_a_line_feed_but_crosses_a_carriage_return() {
        assert_eq!(spans("これは `cargo test` です"), vec![(4, 16)]);
        assert_eq!(spans("`a\nb`"), vec![]);
        assert_eq!(spans("`a\rb`"), vec![(0, 5)]);
        assert_eq!(spans("``"), vec![]);
    }

    #[test]
    fn spans_are_grouped_by_kind_and_may_overlap() {
        // コードブロック全体と、その中で「インラインコード」に見える部分の両方が返る
        assert_eq!(spans("```a```"), vec![(0, 7), (2, 5)]);
        assert_eq!(spans("https://a.example/x と `y`"), vec![(22, 25), (0, 19)]);
    }
}
