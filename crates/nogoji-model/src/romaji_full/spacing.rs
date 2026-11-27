//! 直した並びの前後の空白と句読点、英語の行の短い語の守り。Python の `romaji_full_rules` の後半と同じ。
//!
//! - 空白（ユーザー決定 2026-11-24）: IME をオフにした人が変換キーの代わりに打った空白とみなして消す
//! - IME オフの "," ".": 直した並びのすぐ後（と手前の ","）だけ「、」「。」にする
//! - 英語の行の短い小文字の語（Tokyo to Osaka の to）は、両隣が英単語なら英語として残す（2026-11-24 承認）
//!
//! Python と意図して違うところ: `neighbour_words` の左の語は、改行をまたいで探さない。Python は
//! `re.search(r"[A-Za-z0-9'-]+$", text[:left])` の `$` が末尾の改行の前にも合うので、"Tokyo\nto Osaka" の to の
//! 左の語を "Tokyo" とする。守りは行ごとの決まりなので、Rust は同じ行の語だけを見る（2026-11-25 の決定）。
//!
//! 位置はすべて文字の番号。

use nogoji_core::pytext::{is_decimal, is_digit, is_space};
use nogoji_core::ReadingError;

use super::chars::{is_ascii_alnum, is_lower_word, is_romaji_token, lower, starts_with_particle, to_string, SPACE};
use super::symbol_index::{bundled_symbol_names, SymbolNames};

/// 空白の向こうの語にこの字があれば、URL・メール・ファイル名とみなして空白を残す
const IDENTIFIER_MARKS: &str = "./@:";
/// 空白の手前がこれなら、文や行の区切りの後の空白とみなして残す（読点の後の空白は消す）
const BREAK_CHARS: &str = "\n\t。．！？!?.";
const COMMA: char = ',';
const PERIOD: char = '.';
const JAPANESE_COMMA: &str = "、";
const JAPANESE_PERIOD: &str = "。";
/// 英語の行の、守りの対象にする語の最長の字数
const MAX_SHORT_RUN_CHARS: usize = 3;
/// 隣の語を探すときに飛ばす字（空白と英語の句読点）
const NEIGHBOUR_SKIP: &str = " ,.;:!?\"'()";
/// 行頭の印（"- "、"# "、"1. "、"> "）の字
const LINE_MARKER_CHARS: &str = "-*+#>";
const LINE_NUMBER_ENDS: &str = ".)";
/// CLI のオプション（-r・-la・--release）の頭の字
const OPTION_DASH: char = '-';

/// 並びを `replacement` に直すときに一緒に消す、前後の半角空白の数（0 か 1）。
///
/// 消さないとき: 空白が2つ以上続く、文の端に接する、空白の向こうが URL・メール・ファイル名などの語、
/// 消すと英数字どうしがくっつく（空白の向こうが CLI のオプションで、手前が英数字のときも同じ: pip install -r。
/// 2026-11-26）、手前が文・行の区切りか行頭の印。ただし空白の向こうが表の記号の名前そのものか、
/// 名前＋助詞で始まる続き（next.js・Next.jsde）なら、ふつうの名前と同じく消す（2026-11-25）。向こうの語は、空白に
/// 接する英数字・記号の部分で見る（前の並びを直したあとの「マズnext.js」の next.js）。
pub fn absorbed_spaces(text: &[char], start: usize, end: usize, replacement: &str) -> (usize, usize) {
    absorbed_spaces_with(text, start, end, replacement, bundled_symbol_names())
}

/// `absorbed_spaces` の、記号の名前の打ち方（`SymbolNames`）を渡せるもの。利用者の記号の名前を足した表を渡すと、その名前の
/// 隣の空白も表の名前と同じに扱う（kinou tama.jsde → 昨日Tama.jsで）。
pub fn absorbed_spaces_with(
    text: &[char],
    start: usize,
    end: usize,
    replacement: &str,
    names: &SymbolNames,
) -> (usize, usize) {
    let (Some(first), Some(last)) = (replacement.chars().next(), replacement.chars().last()) else {
        return (0, 0);
    };
    (
        usize::from(absorb_left(text, start, first, names)),
        usize::from(absorb_right(text, end, last, names)),
    )
}

fn absorb_left(text: &[char], start: usize, first: char, names: &SymbolNames) -> bool {
    if start < 2 || text[start - 1] != SPACE || text[start - 2] == SPACE || BREAK_CHARS.contains(text[start - 2]) {
        return false;
    }
    let prefix = &text[..start - 1];
    if ends_with_line_marker(prefix) || gluing(text[start - 2], first) {
        return false;
    }
    !is_identifier(ascii_part(trailing_word(prefix), Side::End), names)
}

fn absorb_right(text: &[char], end: usize, last: char, names: &SymbolNames) -> bool {
    if end + 1 >= text.len() || text[end] != SPACE || " \n\t".contains(text[end + 1]) {
        return false;
    }
    if gluing(last, text[end + 1]) || (is_ascii_alnum(last) && option_at(text, end + 1, false)) {
        return false;
    }
    !is_identifier(ascii_part(leading_word(&text[end + 1..]), Side::Start), names)
}

/// `text[position..]` が CLI のオプション（-r・--release。"-" のあとが英数字）で始まるか（Python の `option_at`。
/// `--?[A-Za-z0-9]`）。`letters_only` なら、"-" のあとが英字のときだけ（-5 は数とみなす: `--?[A-Za-z]`）。
pub fn option_at(text: &[char], position: usize, letters_only: bool) -> bool {
    let allowed = |ch: &char| {
        if letters_only {
            ch.is_ascii_alphabetic()
        } else {
            ch.is_ascii_alphanumeric()
        }
    };
    if text.get(position) != Some(&OPTION_DASH) {
        return false;
    }
    match text.get(position + 1) {
        Some(&OPTION_DASH) => text.get(position + 2).is_some_and(allowed),
        next => next.is_some_and(allowed),
    }
}

fn gluing(left: char, right: char) -> bool {
    is_ascii_alnum(left) && is_ascii_alnum(right)
}

/// Python の `re.search(r"\S+$", text)`: 末尾の空白でない字の並び（なければ空）。
fn trailing_word(text: &[char]) -> &[char] {
    let start = text.iter().rposition(|&ch| is_space(ch)).map_or(0, |i| i + 1);
    &text[start..]
}

/// Python の `re.match(r"\S+", text)`: 頭の空白でない字の並び（なければ空）。
fn leading_word(text: &[char]) -> &[char] {
    let end = text.iter().position(|&ch| is_space(ch)).unwrap_or(text.len());
    &text[..end]
}

#[derive(Debug, Clone, Copy)]
enum Side {
    Start,
    End,
}

/// 語のうち、空白に接する英数字・記号（`[!-~]`）の部分（Python の `_ascii_part`）。その側で英数字・記号で
/// 終わらない（始まらない）ときは、語全体。
fn ascii_part(word: &[char], side: Side) -> &[char] {
    let printable = |ch: &&char| ('!'..='~').contains(*ch);
    let part = match side {
        Side::Start => &word[..word.iter().take_while(printable).count()],
        Side::End => &word[word.len() - word.iter().rev().take_while(printable).count()..],
    };
    if part.is_empty() {
        word
    } else {
        part
    }
}

fn is_identifier(word: &[char], names: &SymbolNames) -> bool {
    !is_symbol_name(word, names) && word.iter().any(|&ch| IDENTIFIER_MARKS.contains(ch))
}

/// 語が、表の記号の名前そのもの（大文字・小文字を問わない）か、名前＋助詞で始まる小文字のローマ字の続きか
/// （next.js・Node.jsde は真。chart.jsx・next.json・.netfoo・next.js/app は偽）。語の終わりの "." "," は除いて見る。
fn is_symbol_name(word: &[char], names: &SymbolNames) -> bool {
    let end = word
        .iter()
        .rposition(|&ch| ch != PERIOD && ch != COMMA)
        .map_or(0, |i| i + 1);
    let word = &word[..end];
    let lowered = lower(word);
    let found = names.prefix_lengths(&lowered).any(|size| {
        let rest = &word[size.min(word.len())..];
        rest.is_empty() || (is_romaji_token(rest) && starts_with_particle(rest, 0))
    });
    found
}

/// 並び（`text[start..]` で始まる）の直前の名前を置き換える表記（記録の respell）。置き換えなければ空。
///
/// 名前が並びにくっついていて（消す空白も手前の句読点もない）、表記と大文字・小文字の違いしかないときだけ。
pub fn respelled_name<'r>(
    text: &[char],
    start: usize,
    respell: &'r str,
    left_absorbed: usize,
    punct_before: &str,
) -> &'r str {
    if respell.is_empty() || left_absorbed > 0 || !punct_before.is_empty() {
        return "";
    }
    let respell_chars: Vec<char> = respell.chars().collect();
    let start = start.min(text.len());
    let typed = &text[start.saturating_sub(respell_chars.len())..start];
    if typed.len() == respell_chars.len() && lower(typed) == lower(&respell_chars) {
        respell
    } else {
        ""
    }
}

/// 行頭の箇条書き・見出し・引用の印で終わるか（Python の `LINE_MARKER.search`）。
///
/// 最後の行が `[ \t]*(?:[-*+#>]+|\d+[.)])(?:[ \t]*\[[ xX]\])?` だけでできているとき。
fn ends_with_line_marker(prefix: &[char]) -> bool {
    let line_start = prefix.iter().rposition(|&ch| ch == '\n').map_or(0, |i| i + 1);
    let line = &prefix[line_start..];
    let mut position = line.iter().take_while(|&&ch| ch == ' ' || ch == '\t').count();
    let marks = line[position..]
        .iter()
        .take_while(|&&ch| LINE_MARKER_CHARS.contains(ch))
        .count();
    if marks > 0 {
        position += marks;
    } else {
        let digits = line[position..].iter().take_while(|&&ch| is_decimal(ch)).count();
        if digits == 0
            || !line
                .get(position + digits)
                .is_some_and(|&ch| LINE_NUMBER_ENDS.contains(ch))
        {
            return false;
        }
        position += digits + 1;
    }
    let rest = &line[position..];
    rest.is_empty() || is_task_box(rest)
}

/// `[ \t]*\[[ xX]\]` だけか。
fn is_task_box(rest: &[char]) -> bool {
    let blanks = rest.iter().take_while(|&&ch| ch == ' ' || ch == '\t').count();
    matches!(&rest[blanks..], ['[', ' ' | 'x' | 'X', ']'])
}

/// 直した並び（`text[..end]` で終わる）の後ろの "," "." を置き換える日本語の句読点。置き換えなければ空。
///
/// - "," は「、」。並びとの間が消す空白1つでもよい。直した文字列が数字で終わり、"," の後ろも数字のときだけ残す
/// - "." は並びの直後のときだけ「。」。直した文字列が英数字で終わる、"..." の一部、直後が英数字のときは残す。
///   `sentence_dot`（文の区切りとして分けた "."）なら、直後が英字でも「。」
pub fn punctuation_after(
    text: &[char],
    end: usize,
    replacement: &str,
    right_absorbed: usize,
    sentence_dot: bool,
) -> &'static str {
    let position = end + right_absorbed;
    let Some(last) = replacement.chars().last() else {
        return "";
    };
    let Some(&mark) = text.get(position).filter(|&&ch| ch == COMMA || ch == PERIOD) else {
        return "";
    };
    let following = text.get(position + 1).copied();
    if mark == COMMA {
        let between_digits = is_digit(last) && following.is_some_and(is_digit);
        return if between_digits { "" } else { JAPANESE_COMMA };
    }
    if right_absorbed > 0 || is_ascii_alnum(last) {
        return "";
    }
    if following == Some(PERIOD) || (following.is_some_and(is_ascii_alnum) && !sentence_dot) {
        return "";
    }
    JAPANESE_PERIOD
}

/// 直した並び（`text[start..]` で始まる）の手前の "," を置き換える「、」。置き換えなければ空。
///
/// 並びとの間は消す空白1つまで。数字にはさまれた "," は残す。
pub fn punctuation_before(text: &[char], start: usize, replacement: &str, left_absorbed: usize) -> &'static str {
    let Some(first) = replacement.chars().next() else {
        return "";
    };
    let Some(position) = start.checked_sub(left_absorbed + 1) else {
        return "";
    };
    if text.get(position) != Some(&COMMA) {
        return "";
    }
    let before_digit = position > 0 && is_digit(text[position - 1]);
    if before_digit && is_digit(first) {
        ""
    } else {
        JAPANESE_COMMA
    }
}

fn is_neighbour_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '\'' || ch == '-'
}

/// `text[start..end]` の左右で、空白と英語の句読点を飛ばした先の ASCII の語（同じ行の中だけ）。なければ `None`。
pub fn neighbour_words(text: &[char], start: usize, end: usize) -> (Option<String>, Option<String>) {
    let mut left = start;
    while left > 0 && NEIGHBOUR_SKIP.contains(text[left - 1]) {
        left -= 1;
    }
    let mut right = end;
    while right < text.len() && NEIGHBOUR_SKIP.contains(text[right]) {
        right += 1;
    }
    let before_start = text[..left]
        .iter()
        .rposition(|&ch| !is_neighbour_char(ch))
        .map_or(0, |i| i + 1);
    let after_len = text[right..].iter().take_while(|&&ch| is_neighbour_char(ch)).count();
    let word = |chars: &[char]| (!chars.is_empty()).then(|| to_string(chars));
    (word(&text[before_start..left]), word(&text[right..right + after_len]))
}

/// 並びが、空白のない `MAX_SHORT_RUN_CHARS` 字以下の小文字の語で、両隣が英単語（`is_english_word`）か。
pub fn is_short_word_between_english(
    text: &[char],
    start: usize,
    end: usize,
    is_english_word: impl Fn(&str) -> Result<bool, ReadingError>,
) -> Result<bool, ReadingError> {
    let run = &text[start..end];
    let lowercase_word = run.iter().all(char::is_ascii_alphabetic) && !run.is_empty() && is_lower_word(run);
    if run.len() > MAX_SHORT_RUN_CHARS || !lowercase_word {
        return Ok(false);
    }
    let (Some(before), Some(after)) = neighbour_words(text, start, end) else {
        return Ok(false);
    };
    Ok(is_english_word(&before)? && is_english_word(&after)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::to_chars;

    #[test]
    fn neighbour_words_stay_on_the_same_line() {
        // Python は "\n" の前の語も拾う（`$` が末尾の改行の前に合う）。守りは行ごとなので、Rust は拾わない（意図した違い）
        let text = to_chars("Tokyo\nto Osaka");
        assert_eq!(neighbour_words(&text, 6, 8), (None, Some("Osaka".to_string())));
        let text = to_chars("Tokyo to Osaka");
        assert_eq!(
            neighbour_words(&text, 6, 8),
            (Some("Tokyo".to_string()), Some("Osaka".to_string()))
        );
    }
}
