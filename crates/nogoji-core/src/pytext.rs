//! Python の文字列の扱い（`str.isspace` / `str.isalnum` / `str.strip` / `unicodedata.category`）を、同じ結果で再現する。
//!
//! Rust の `char::is_whitespace` や `char::is_alphanumeric` は、Python と一致しない文字がある
//! （例: U+001C〜U+001F は Python では空白、Rust では空白でない）。
//! そこで、検証に使った Python（3.12 / Unicode 15.0）の分類を表にして持つ（`unicode_tables.rs`）。

use crate::unicode_tables::{PY_ALNUM, PY_DECIMAL, PY_DIGIT, PY_SPACE, PY_SYMBOL};

pub use crate::unicode_tables::UNICODE_VERSION;

fn in_table(table: &[(u32, u32)], ch: char) -> bool {
    let code = u32::from(ch);
    let index = table.partition_point(|&(_, high)| high < code);
    table.get(index).is_some_and(|&(low, _)| low <= code)
}

/// Python の `str.isspace()`（正規表現の `\s` も同じ）。
pub fn is_space(ch: char) -> bool {
    in_table(PY_SPACE, ch)
}

/// Python の `str.isalnum()`。
pub fn is_alnum(ch: char) -> bool {
    in_table(PY_ALNUM, ch)
}

/// Python の `str.isdigit()`（10進の数字に加えて、上付き数字・丸数字なども真）。
pub fn is_digit(ch: char) -> bool {
    in_table(PY_DIGIT, ch)
}

/// Python の `str.isdecimal()`（正規表現の `\d` も同じ。Unicode の Nd）。
pub fn is_decimal(ch: char) -> bool {
    in_table(PY_DECIMAL, ch)
}

/// Unicode の一般カテゴリが P（句読点・括弧）か S（記号）。
pub fn is_symbol(ch: char) -> bool {
    in_table(PY_SYMBOL, ch)
}

/// Python の `str.strip()`。前後の空白を外した範囲を返す。
pub(crate) fn strip(chars: &[char]) -> &[char] {
    let start = chars.iter().position(|&ch| !is_space(ch)).unwrap_or(chars.len());
    let end = chars
        .iter()
        .rposition(|&ch| !is_space(ch))
        .map_or(start, |last| last + 1);
    &chars[start..end]
}

pub(crate) fn to_chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

pub(crate) fn to_string(chars: &[char]) -> String {
    chars.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_separators_are_spaces_like_python() {
        assert!(is_space('\u{1c}') && is_space('\u{1f}') && is_space('\u{85}') && is_space('\u{3000}'));
        assert!(!is_space('\u{200b}') && !is_space('a'));
    }

    #[test]
    fn alnum_covers_kana_kanji_and_number_like_symbols() {
        assert!(is_alnum('あ') && is_alnum('漢') && is_alnum('a') && is_alnum('７') && is_alnum('①'));
        assert!(!is_alnum('。') && !is_alnum('-') && !is_alnum('😀') && !is_alnum('\u{3099}'));
    }

    #[test]
    fn digits_follow_python_isdigit_and_isdecimal() {
        assert!(is_digit('7') && is_digit('７') && is_digit('²') && is_digit('①') && is_digit('٣'));
        assert!(!is_digit('一') && !is_digit('½') && !is_digit('a'));
        assert!(is_decimal('7') && is_decimal('７') && is_decimal('٣'));
        assert!(!is_decimal('²') && !is_decimal('①'));
    }

    #[test]
    fn symbols_are_punctuation_and_symbol_categories() {
        assert!(is_symbol('。') && is_symbol('+') && is_symbol('😀') && is_symbol('「'));
        assert!(!is_symbol('あ') && !is_symbol(' ') && !is_symbol('1'));
    }

    #[test]
    fn strip_removes_python_spaces_on_both_sides() {
        let chars = to_chars("\u{1c} \u{3000}ねこ と いぬ\r\n");
        assert_eq!(to_string(strip(&chars)), "ねこ と いぬ");
        assert!(strip(&to_chars(" \n")).is_empty());
        assert!(strip(&[]).is_empty());
    }
}
