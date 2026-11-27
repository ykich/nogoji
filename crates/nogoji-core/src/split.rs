//! モデルに1回で渡す単位（全文・行・文）に入力を分ける。Python の `text_split` と同じ結果を出す。
//!
//! - どの分け方でも、返した断片を順につなぐと必ず元の文字列に戻る
//! - 保護範囲（コードブロック・インラインコード・URL）は、入力の全文に対して1回だけ求める
//! - 断片をモデルに通す（`send`）のは、保護範囲の外に文字（仮名・漢字・英数字）が1つでもあるときだけ
//!
//! 文の分け方（`Sentences`）の決まり:
//! - 文末は「。！？」と半角の「!?」。直後に続く文末の記号と閉じ括弧は、前の文に付ける
//! - 半角のピリオドでは切らない。半角の「!?」は、直後が英数字なら切らない
//! - 括弧と半角の二重引用符の内側、保護範囲の内側では切らない
//! - 閉じられていない括弧や二重引用符があれば、そこから行末までを1文として扱う

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::protected::protected_spans_chars;
use crate::pytext::{is_alnum, is_space, to_chars, to_string};
use crate::text::{Span, SpanSet};

const FULL_WIDTH_SENTENCE_ENDS: &str = "。！？";
const HALF_WIDTH_SENTENCE_ENDS: &str = "!?";
const OPENING_BRACKETS: &str = "「『（(［[｛{〈《【“‘";
const CLOSING_BRACKETS: &str = "」』）)］]｝}〉》】”’";
const ASCII_DOUBLE_QUOTE: char = '"';

/// 入力の分け方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitMode {
    /// 全文を1つで通す
    None,
    /// 行ごと
    Lines,
    /// 行をさらに文ごと
    Sentences,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("分け方が不正: {0}（none, lines, sentences）")]
pub struct InvalidSplitMode(pub String);

impl FromStr for SplitMode {
    type Err = InvalidSplitMode;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "none" => Ok(SplitMode::None),
            "lines" => Ok(SplitMode::Lines),
            "sentences" => Ok(SplitMode::Sentences),
            other => Err(InvalidSplitMode(other.to_string())),
        }
    }
}

/// 断片と、それをモデルに通すかどうか。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub text: String,
    pub send: bool,
}

fn is_sentence_end_char(ch: char) -> bool {
    FULL_WIDTH_SENTENCE_ENDS.contains(ch) || HALF_WIDTH_SENTENCE_ENDS.contains(ch)
}

/// `chars[index]` で文を切ってよいか（括弧の外にいる前提）。
fn is_sentence_end(chars: &[char], index: usize, line_end: usize, protected: &SpanSet) -> bool {
    let ch = chars[index];
    if !is_sentence_end_char(ch) || protected.contains(index) {
        return false;
    }
    let followed_by_alnum = index + 1 < line_end && chars[index + 1].is_ascii_alphanumeric();
    !(HALF_WIDTH_SENTENCE_ENDS.contains(ch) && followed_by_alnum)
}

/// 範囲の前後の空白を外す。空白だけなら `None`。
fn trim(chars: &[char], span: Span) -> Option<Span> {
    let Span { mut start, mut end } = span;
    while start < end && is_space(chars[start]) {
        start += 1;
    }
    while end > start && is_space(chars[end - 1]) {
        end -= 1;
    }
    (start < end).then_some(Span::new(start, end))
}

/// 文末の記号から始めて、続く文末の記号と閉じ括弧を含めた文の終わりを返す。
fn sentence_end_after(chars: &[char], index: usize, line_end: usize) -> usize {
    let mut end = index + 1;
    while end < line_end && (is_sentence_end_char(chars[end]) || CLOSING_BRACKETS.contains(chars[end])) {
        end += 1;
    }
    end
}

/// 1行（`line` の範囲）を文に分けた範囲。前後の空白は含めない。
fn sentence_spans(chars: &[char], line: Span, protected: &SpanSet) -> Vec<Span> {
    let mut spans = Vec::new();
    let (mut start, mut index) = (line.start, line.start);
    let mut depth = 0usize;
    let mut in_quote = false;
    while index < line.end {
        let ch = chars[index];
        if protected.contains(index) {
            index += 1;
        } else if OPENING_BRACKETS.contains(ch) {
            depth += 1;
            index += 1;
        } else if CLOSING_BRACKETS.contains(ch) {
            depth = depth.saturating_sub(1);
            index += 1;
        } else if ch == ASCII_DOUBLE_QUOTE {
            in_quote = !in_quote;
            index += 1;
        } else if depth == 0 && !in_quote && is_sentence_end(chars, index, line.end, protected) {
            let end = sentence_end_after(chars, index, line.end);
            spans.push(Span::new(start, end));
            (start, index) = (end, end);
        } else {
            index += 1;
        }
    }
    if start < line.end {
        spans.push(Span::new(start, line.end));
    }
    spans.into_iter().filter_map(|span| trim(chars, span)).collect()
}

/// 1行を文に分けた範囲（前後の空白は含めない）。単位は文字（Unicode スカラー値）。
pub fn split_sentence_spans(line: &str) -> Vec<Span> {
    let chars = to_chars(line);
    sentence_spans(
        &chars,
        Span::new(0, chars.len()),
        &SpanSet::new(&protected_spans_chars(&chars)),
    )
}

/// 断片をモデルに通すか。保護範囲の外に、文字（仮名・漢字・英数字）が1つでもあれば通す。
fn should_send(chars: &[char], span: Span, protected: &SpanSet) -> bool {
    (span.start..span.end).any(|index| is_alnum(chars[index]) && !protected.contains(index))
}

fn piece(chars: &[char], start: usize, end: usize, send: bool) -> Piece {
    Piece {
        text: to_string(&chars[start..end]),
        send,
    }
}

/// 1行（改行を除いた範囲）を断片にする。
fn line_pieces(chars: &[char], line: Span, mode: SplitMode, protected: &SpanSet) -> Vec<Piece> {
    let Some(core) = trim(chars, line) else {
        return if line.start < line.end {
            vec![piece(chars, line.start, line.end, false)]
        } else {
            Vec::new()
        };
    };
    let spans = if mode == SplitMode::Lines {
        vec![core]
    } else {
        sentence_spans(chars, line, protected)
    };
    let mut pieces = Vec::new();
    let mut position = line.start;
    for span in spans {
        if span.start > position {
            pieces.push(piece(chars, position, span.start, false));
        }
        pieces.push(piece(chars, span.start, span.end, should_send(chars, span, protected)));
        position = span.end;
    }
    if position < line.end {
        pieces.push(piece(chars, position, line.end, false));
    }
    pieces
}

/// position から始まる改行（CRLF / LF / CR）の文字数。改行でなければ 0。
fn newline_length(chars: &[char], position: usize) -> usize {
    match (chars.get(position), chars.get(position + 1)) {
        (Some('\r'), Some('\n')) => 2,
        (Some('\n' | '\r'), _) => 1,
        _ => 0,
    }
}

/// `text` を断片の並びにする。断片を順につなぐと `text` に戻る。
///
/// `None` は全文をそのまま1つの断片にして、必ず通す（空の入力でも、空の断片を1つ返す。Python と同じ）。
/// `Lines` と `Sentences` では、空行、行頭・行末の空白、文と文の間の空白、改行、記号だけの断片、
/// 中身がすべて保護範囲の中にある断片は通さない。空の断片は返さない。
pub fn split_pieces(text: &str, mode: SplitMode) -> Vec<Piece> {
    if mode == SplitMode::None {
        return vec![Piece {
            text: text.to_string(),
            send: true,
        }];
    }
    let chars = to_chars(text);
    let protected = SpanSet::new(&protected_spans_chars(&chars));
    let mut pieces = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        let line_end = (position..chars.len())
            .find(|&index| chars[index] == '\n' || chars[index] == '\r')
            .unwrap_or(chars.len());
        pieces.extend(line_pieces(&chars, Span::new(position, line_end), mode, &protected));
        let newline_end = line_end + newline_length(&chars, line_end);
        if newline_end > line_end {
            pieces.push(piece(&chars, line_end, newline_end, false));
        }
        position = newline_end;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str, mode: SplitMode) -> Vec<(String, bool)> {
        split_pieces(text, mode)
            .into_iter()
            .map(|piece| (piece.text, piece.send))
            .collect()
    }

    fn owned(items: &[(&str, bool)]) -> Vec<(String, bool)> {
        items.iter().map(|&(text, send)| (text.to_string(), send)).collect()
    }

    #[test]
    fn none_sends_the_whole_text_even_when_empty() {
        assert_eq!(
            pieces("一行目\n二行目", SplitMode::None),
            owned(&[("一行目\n二行目", true)])
        );
        assert_eq!(pieces("", SplitMode::None), owned(&[("", true)]));
    }

    #[test]
    fn lines_keep_newline_kinds_and_outer_whitespace_out_of_the_model() {
        let text = "  犬が歩く \r\n\r猫が寝る\n";
        let expected = [
            ("  ", false),
            ("犬が歩く", true),
            (" ", false),
            ("\r\n", false),
            ("\r", false),
            ("猫が寝る", true),
            ("\n", false),
        ];
        assert_eq!(pieces(text, SplitMode::Lines), owned(&expected));
    }

    #[test]
    fn symbol_only_and_fully_protected_lines_are_not_sent() {
        let text = "---\nhttps://example.com/a\n```\nlet a = 1;\n```\n`x` を使う";
        let sent: Vec<String> = split_pieces(text, SplitMode::Lines)
            .into_iter()
            .filter(|p| p.send)
            .map(|p| p.text)
            .collect();
        assert_eq!(sent, vec!["`x` を使う".to_string()]);
    }

    #[test]
    fn sentences_split_after_closing_marks_and_skip_spaces_between() {
        let text = "雨が降った！？」 傘を忘れた。帰る";
        let expected = [
            ("雨が降った！？」", true),
            (" ", false),
            ("傘を忘れた。", true),
            ("帰る", true),
        ];
        assert_eq!(pieces(text, SplitMode::Sentences), owned(&expected));
    }

    #[test]
    fn sentences_do_not_split_inside_brackets_quotes_urls_or_before_ascii_alnum() {
        for text in [
            "彼は「待って。まだだ」と言った",
            "say \"no! stop\" now",
            "見て https://example.com/a?b=1 ね",
            "v1!2 と a?b",
        ] {
            assert_eq!(split_pieces(text, SplitMode::Sentences).len(), 1, "{text}");
        }
    }

    #[test]
    fn unclosed_bracket_keeps_the_rest_of_the_line_together() {
        let spans = split_sentence_spans("そうだね(笑 行こう。うん。");
        assert_eq!(spans, vec![Span::new(0, 14)]);
    }

    #[test]
    fn unknown_mode_name_is_an_error() {
        assert_eq!("words".parse::<SplitMode>(), Err(InvalidSplitMode("words".to_string())));
        assert_eq!("lines".parse::<SplitMode>(), Ok(SplitMode::Lines));
    }
}
