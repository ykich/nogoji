//! 文字の判定と、文字の列（`&[char]`）の小さな道具。Python の正規表現・`str` のメソッドと同じ結果にする。
//!
//! 位置はすべて文字（Unicode スカラー値）の番号（Python の `str` の添字と同じ）。

/// 語の切れ目とみなす、後ろに続くローマ字（助詞・です・敬称）。Python の `romaji_full_guess.PARTICLES`
pub const PARTICLES: [&str; 19] = [
    "no", "wo", "ni", "de", "ga", "ha", "wa", "to", "mo", "he", "ya", "kara", "made", "desu", "dake", "san", "sama",
    "kun", "chan",
];
pub const SPACE: char = ' ';

pub fn to_string(chars: &[char]) -> String {
    chars.iter().collect()
}

pub fn to_chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

/// `chars[position..]` が `prefix` で始まるか（Python の `str.startswith(prefix, position)`）。
pub fn starts_with_at(chars: &[char], position: usize, prefix: &str) -> bool {
    position <= chars.len()
        && prefix
            .chars()
            .enumerate()
            .all(|(i, ch)| chars.get(position + i) == Some(&ch))
}

/// `chars[..end]` が `suffix` で終わるか（Python の `str.endswith(suffix, 0, end)`）。
pub fn ends_with_at(chars: &[char], end: usize, suffix: &str) -> bool {
    let suffix: Vec<char> = suffix.chars().collect();
    end <= chars.len() && end >= suffix.len() && chars[end - suffix.len()..end] == suffix[..]
}

/// `chars[position..]` が助詞のどれかで始まるか。
pub fn starts_with_particle(chars: &[char], position: usize) -> bool {
    PARTICLES.iter().any(|p| starts_with_at(chars, position, p))
}

/// `chars[..end]` が助詞のどれかで終わるか。
pub fn ends_with_particle(chars: &[char], end: usize) -> bool {
    PARTICLES.iter().any(|p| ends_with_at(chars, end, p))
}

fn is_lower_or_hyphen(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch == '-'
}

/// 頭の1字の後ろが `(?:[a-z-]|n')*` で全部覆えるか。"'" は直前が n（頭の字ではない）のときだけ。
fn rest_is_romaji(chars: &[char]) -> bool {
    (1..chars.len()).all(|i| is_lower_or_hyphen(chars[i]) || (chars[i] == '\'' && i >= 2 && chars[i - 1] == 'n'))
}

/// Python の `ROMAJI_TOKEN.fullmatch`（`[a-z](?:[a-z-]|n')*`）。
pub fn is_romaji_token(chars: &[char]) -> bool {
    chars.first().is_some_and(char::is_ascii_lowercase) && rest_is_romaji(chars)
}

/// Python の `CAPITALISED_TOKEN.fullmatch`（`[A-Z](?:[a-z-]|n')+`）。
pub fn is_capitalised_token(chars: &[char]) -> bool {
    chars.len() >= 2 && chars[0].is_ascii_uppercase() && rest_is_romaji(chars)
}

/// ASCII の英数字か（Python の `ch.isascii() and ch.isalnum()`）。
pub fn is_ascii_alnum(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
}

/// ASCII の英字だけからなる、空でない語か（Python の `isascii() and isalpha()`）。
pub fn is_ascii_alpha_word(chars: &[char]) -> bool {
    !chars.is_empty() && chars.iter().all(char::is_ascii_alphabetic)
}

/// Python の `str.isalpha()`（空なら偽）。
pub fn is_alpha_word(chars: &[char]) -> bool {
    !chars.is_empty() && chars.iter().all(|ch| ch.is_alphabetic())
}

/// Python の `str.islower()`: 大文字・小文字のある字が1つ以上あり、それがすべて小文字。
pub fn is_lower_word(chars: &[char]) -> bool {
    let cased: Vec<&char> = chars
        .iter()
        .filter(|ch| ch.is_lowercase() || ch.is_uppercase())
        .collect();
    !cased.is_empty() && cased.iter().all(|ch| ch.is_lowercase())
}

/// Python の `str.isupper()`: 大文字・小文字のある字が1つ以上あり、それがすべて大文字（"D2" は真、"11"・"" は偽）。
pub fn is_upper_word(chars: &[char]) -> bool {
    let cased: Vec<&char> = chars
        .iter()
        .filter(|ch| ch.is_lowercase() || ch.is_uppercase())
        .collect();
    !cased.is_empty() && cased.iter().all(|ch| ch.is_uppercase())
}

/// Python の `str.lower()`。
pub fn lower(chars: &[char]) -> Vec<char> {
    chars.iter().flat_map(|ch| ch.to_lowercase()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(text: &str) -> Vec<char> {
        to_chars(text)
    }

    #[test]
    fn romaji_token_needs_n_before_apostrophe() {
        assert!(is_romaji_token(&c("kin'en")) && is_romaji_token(&c("me-ru")) && is_romaji_token(&c("a")));
        assert!(!is_romaji_token(&c("n'a")) && !is_romaji_token(&c("ka'ki")) && !is_romaji_token(&c("-a")));
        assert!(
            is_capitalised_token(&c("Kin'en")) && !is_capitalised_token(&c("K")) && !is_capitalised_token(&c("KA"))
        );
        assert!(!is_capitalised_token(&c("N'a")));
    }

    #[test]
    fn upper_words_need_a_cased_char() {
        assert!(is_upper_word(&c("D2")) && is_upper_word(&c("GO")) && is_upper_word(&c("A-B")));
        assert!(!is_upper_word(&c("11")) && !is_upper_word(&c("")) && !is_upper_word(&c("Go")));
    }

    #[test]
    fn starts_and_ends_at_positions() {
        let text = c("vercelno");
        assert!(starts_with_at(&text, 6, "no") && !starts_with_at(&text, 7, "no") && starts_with_at(&text, 8, ""));
        assert!(ends_with_at(&text, 8, "no") && !ends_with_at(&text, 1, "no"));
    }
}
