//! 語の中の切れ目を見つける規則のうち、`runs` から分けたもの（Python の `romaji_full_splits`。2026-11-26）。モデルを使わない。
//!
//! - 大文字の語のあいだの助詞（`inner_particle_spans`。ChatGPTtoClaude の to）。呼ぶのは `runs::caps_particle_parts`
//! - 版のある名前（`versioned_name_split`。Python3.12de の Python3.12）と、"-" でつないだ名前（`hyphenated_name_split`。
//!   Coca-Colaga の Coca-Cola）。呼ぶのは `name_split`
//!
//! 表の索引は `tails::SpellingIndex`（inner_words・inner_sizes・lowered を使う）。続きを認めるかは呼ぶ側の関数で決める。

use nogoji_core::ReadingError;

use super::chars::{is_upper_word, lower, starts_with_at, starts_with_particle, to_string};
use super::kana::is_readable;
use super::multi_caps::MAX_MULTI_CAPS_CHARS;
use super::segment::ExtraWord;
use super::table::EnglishTable;
use super::tails::{SpellingIndex, MIN_CAPS_WORD_CHARS};

/// 大文字の語のあいだに挟まった助詞（ChatGPTtoClaude の to）。長い助詞から試す
const INNER_PARTICLES: [&str; 11] = ["kara", "made", "to", "ya", "no", "de", "ni", "wo", "ga", "ha", "mo"];
const TO: &str = "to";
/// 略語・大文字の並びとみなす最短の字数（`tails::MIN_CAPS_WORD_CHARS` と同じ）
const MIN_ACRONYM_CHARS: usize = MIN_CAPS_WORD_CHARS;
const DOT: char = '.';
const HYPHEN: char = '-';

/// 語の中の、大文字の語のあいだの助詞の範囲（小文字の直後に大文字が来るところだけを見る）。条件は `inner_particle`。
pub(super) fn inner_particle_spans(
    token: &[char],
    index: &SpellingIndex,
    english_word: ExtraWord,
) -> Result<Vec<(usize, usize)>, ReadingError> {
    let mut spans = Vec::new();
    for right in 1..token.len() {
        if token[right].is_ascii_uppercase() && token[right - 1].is_ascii_lowercase() {
            if let Some(length) = inner_particle(token, right, index, english_word)? {
                spans.push((right - length, right));
            }
        }
    }
    Ok(spans)
}

/// `token[right]`（大文字）の直前の小文字が、大文字の語のあいだの助詞なら、その字数（Python の `_inner_particle`）。
///
/// 前の語（表の表記か大文字の並び）があり、前の語が表の表記でなければ前の語＋助詞が表の語・読める語・英単語でなく、
/// 両側が略語でなく（to なら片側でも略語でなく）、to なら両側が表の表記のとき。当てはまらなければ `None`。
fn inner_particle(
    token: &[char],
    right: usize,
    index: &SpellingIndex,
    english_word: ExtraWord,
) -> Result<Option<usize>, ReadingError> {
    for particle in INNER_PARTICLES {
        let length = particle.len();
        if right < length + 1 || !starts_with_at(token, right - length, particle) {
            continue;
        }
        let start = right - length;
        let Some((word_start, table_word)) = word_before(token, start, index) else {
            continue;
        };
        let word = &token[word_start..start];
        if !table_word && known_or_readable(&token[word_start..right], index, english_word)? {
            continue;
        }
        if particle == TO && !(table_word && table_word_after(token, right, index)) {
            continue;
        }
        let (upper, after) = (is_upper_word(word), acronym_after(token, right, index));
        if (upper && after) || (particle == TO && (upper || after)) {
            continue;
        }
        return Ok(Some(length));
    }
    Ok(None)
}

/// `token[..end]` の終わりの語の始まりと、表の表記か。表の表記（大文字か語の頭で始まる、長いもの）、大文字の並び
/// （`MIN_ACRONYM_CHARS` 字以上）の順に探す。なければ `None`。
fn word_before(token: &[char], end: usize, index: &SpellingIndex) -> Option<(usize, bool)> {
    for &size in &index.inner_sizes {
        let Some(start) = end.checked_sub(size) else {
            continue;
        };
        if index.inner_words.contains(&token[start..end]) && (start == 0 || token[start].is_ascii_uppercase()) {
            return Some((start, true));
        }
    }
    let caps = end
        - token[..end]
            .iter()
            .rev()
            .take_while(|ch| ch.is_ascii_uppercase())
            .count();
    (end - caps >= MIN_ACRONYM_CHARS).then_some((caps, false))
}

/// 語（小文字にして）が表の語か、ローマ字としてすべて読めるか、英単語かを見る関数が英単語とみなすか。
fn known_or_readable(word: &[char], index: &SpellingIndex, english_word: ExtraWord) -> Result<bool, ReadingError> {
    let lowered = lower(word);
    let text = to_string(&lowered);
    if index.has_lowered(&text) || is_readable(&lowered) {
        return Ok(true);
    }
    match english_word {
        Some(english) => english(&text),
        None => Ok(false),
    }
}

/// `token[start..]` の頭が表の表記（大文字を含むもの）で、そのあとが語の終わり・大文字・助詞で始まる小文字か
/// （Claudeno・Rustwo。Goal の Go は表の表記とみなさない）。
fn table_word_after(token: &[char], start: usize, index: &SpellingIndex) -> bool {
    index.inner_sizes.iter().any(|&size| {
        let end = start + size;
        end <= token.len()
            && index.inner_words.contains(&token[start..end])
            && (end == token.len() || !token[end].is_ascii_lowercase() || starts_with_particle(token, end))
    })
}

/// `token[start..]` の頭の語が略語（大文字だけの表の表記か、`MIN_ACRONYM_CHARS` 字以上の大文字の並び）か。
fn acronym_after(token: &[char], start: usize, index: &SpellingIndex) -> bool {
    let spelled = index.inner_sizes.iter().any(|&size| {
        let word = token.get(start..start + size);
        word.is_some_and(|word| index.inner_words.contains(word) && is_upper_word(word))
    });
    if spelled {
        return true;
    }
    let mut end = start + token[start..].iter().take_while(|ch| ch.is_ascii_uppercase()).count();
    if token.get(end).is_some_and(char::is_ascii_lowercase) && end > start {
        end -= 1; // 最後の大文字は次の語の頭（PDFViewer の V）
    }
    end - start >= MIN_ACRONYM_CHARS
}

/// 語の頭が版のある名前（Python3.12、v1.2.3、iOS17.2）で、そのあとが続き（`tail_allowed`）なら (名前の終わり, 表記)。
///
/// 数字で始まる語（192.168.0.1de）は名前でない。名前の頭が表の記号の名前（`names`）の打ち方どおり（python3）なら、
/// その部分を表記にする（python3.12 → Python3.12）。英字の部分が小文字だけでローマ字として読め、表の記号の名前の頭でも
/// なければ名前でない（gozen9.30ni）。
pub(super) fn versioned_name_split(
    token: &[char],
    names: &EnglishTable,
    tail_allowed: impl Fn(&[char]) -> Result<bool, ReadingError>,
) -> Result<Option<(usize, Option<String>)>, ReadingError> {
    let Some((letters_end, end)) = versioned_name(token) else {
        return Ok(None);
    };
    if end >= token.len() || !tail_allowed(&token[end..])? {
        return Ok(None);
    }
    let name = to_string(&token[..end]);
    let letters = &name[..letters_end]; // 英字は ASCII なので、字の位置とバイトの位置が同じ
    let lower_only = letters.chars().all(|ch| ch.is_ascii_lowercase());
    let readable = is_readable(&token[..letters_end]);
    if lower_only && readable && !names.entries().any(|(key, _)| key.starts_with(letters)) {
        return Ok(None); // ローマ字の語と数字（gozen9.30ni）は名前でない
    }
    let respelled = names
        .entries()
        .filter(|(key, spelling)| name.starts_with(key) && spelling != key && spelling.to_lowercase() == *key)
        .max_by_key(|(key, _)| key.len());
    Ok(Some((
        end,
        respelled.map(|(key, spelling)| format!("{spelling}{}", &name[key.len()..])),
    )))
}

/// 語の頭の `[A-Za-z]+\d+(?:\.\d+)+`（Python の `VERSIONED_NAME.match`）の、英字の終わりと名前の終わり。
fn versioned_name(token: &[char]) -> Option<(usize, usize)> {
    let letters_end = token.iter().take_while(|ch| ch.is_ascii_alphabetic()).count();
    let digits = |from: usize| token[from..].iter().take_while(|ch| ch.is_ascii_digit()).count();
    let digits_end = letters_end + digits(letters_end);
    if letters_end == 0 || digits_end == letters_end {
        return None;
    }
    let mut end = digits_end;
    while token.get(end) == Some(&DOT) && token.get(end + 1).is_some_and(char::is_ascii_digit) {
        end += 1 + digits(end + 1);
    }
    (end > digits_end).then_some((letters_end, end))
}

/// 語が "-" でつないだ名前（どの部分も大文字か数字で始まる: Coca-Cola、7-Eleven、R2-D2）と続きなら、名前の終わり。
///
/// 最後の部分の、最後の大文字・数字より後ろで、続きが認められる（`tail_allowed(最後の部分の頭, 続き)`）最初の切れ目
/// （Colaga → Cola＋ga、Elevende → Eleven＋de）。当てはまらなければ `None`。
pub(super) fn hyphenated_name_split(
    token: &[char],
    tail_allowed: impl Fn(&[char], &[char]) -> Result<bool, ReadingError>,
) -> Result<Option<usize>, ReadingError> {
    // 切れ目ごとの判定が語の長さに比例するので、長い語は切らない（実際の "-" でつないだ名前は短い）
    if token.len() > MAX_MULTI_CAPS_CHARS {
        return Ok(None);
    }
    let head_end = hyphenated_head(token);
    let last = &token[head_end..];
    let last_ok = last
        .first()
        .is_some_and(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
        && last.iter().all(char::is_ascii_alphanumeric);
    if head_end == 0 || !last_ok {
        return Ok(None);
    }
    // last は大文字か数字で始まるので、小文字でない字が少なくとも1つある
    let first = last.iter().rposition(|ch| !ch.is_ascii_lowercase()).unwrap_or(0) + 1;
    for split in first..last.len().saturating_sub(1) {
        if tail_allowed(&last[..split], &last[split..])? {
            return Ok(Some(head_end + split));
        }
    }
    Ok(None)
}

/// 語の頭の `(?:[A-Z0-9][A-Za-z0-9]*-)+`（Python の `HYPHENATED_HEAD.match`）の終わり。なければ 0。
fn hyphenated_head(token: &[char]) -> usize {
    let mut end = 0;
    while token
        .get(end)
        .is_some_and(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
    {
        let part_end = end
            + 1
            + token[end + 1..]
                .iter()
                .take_while(|ch| ch.is_ascii_alphanumeric())
                .count();
        if token.get(part_end) != Some(&HYPHEN) {
            break;
        }
        end = part_end + 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::to_chars;
    use crate::romaji_full::runs::Spellings;

    fn index() -> SpellingIndex {
        let spellings: Spellings = ["ChatGPT", "Claude", "Go", "Rust", "TypeScript", "HTML", "PDF"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        SpellingIndex::new(&spellings)
    }

    fn spans(token: &str) -> Vec<(usize, usize)> {
        inner_particle_spans(&to_chars(token), &index(), None).expect("判定")
    }

    #[test]
    fn particles_between_table_words() {
        assert_eq!(spans("ChatGPTtoClaudeno"), [(7, 9)]);
        assert_eq!(spans("TypeScripttoGotoRust"), [(10, 12), (14, 16)]);
        // to の片側が略語・両側が略語・ふつうの語のあいだの to は切らない
        assert!(spans("HTMLtoPDF").is_empty() && spans("TexttoSpeech").is_empty());
    }

    #[test]
    fn versioned_names() {
        let names = EnglishTable::from_pairs([("python3", "Python3")]);
        let allow = |tail: &[char]| -> Result<bool, ReadingError> { Ok(to_string(tail) == "de") };
        let split = |token: &str| versioned_name_split(&to_chars(token), &names, allow).expect("判定");
        assert_eq!(split("Python3.12de"), Some((10, None)));
        assert_eq!(split("python3.12de"), Some((10, Some("Python3.12".to_string()))));
        assert_eq!(split("gozen9.30de"), None);
        assert_eq!(split("192.168.0.1de"), None);
        assert_eq!(split("Python3de"), None);
    }

    #[test]
    fn hyphenated_names() {
        let allow = |_: &[char], tail: &[char]| -> Result<bool, ReadingError> { Ok(to_string(tail) == "ga") };
        let split = |token: &str| hyphenated_name_split(&to_chars(token), allow).expect("判定");
        assert_eq!(split("Coca-Colaga"), Some(9));
        assert_eq!(split("A-B-cdga"), None);
        assert_eq!(split("Colaga"), None);
        assert_eq!(hyphenated_head(&to_chars("R2-D2-x")), 6);
    }

    #[test]
    fn long_hyphenated_token_is_not_split() {
        let allow = |_: &[char], _: &[char]| -> Result<bool, ReadingError> { Ok(true) };
        let fits = format!("A-B{}", "x".repeat(MAX_MULTI_CAPS_CHARS - 3));
        let long = format!("A-B{}", "x".repeat(MAX_MULTI_CAPS_CHARS));
        let started = std::time::Instant::now();
        assert_eq!(hyphenated_name_split(&to_chars(&long), allow).expect("判定"), None);
        assert_eq!(
            hyphenated_name_split(&to_chars(&"A-B".repeat(30)), allow).expect("判定"),
            None
        );
        assert!(started.elapsed().as_secs() < 1);
        // 上限ちょうどは今までどおり見る（allow が常に真なので、最初の切れ目）
        assert!(hyphenated_name_split(&to_chars(&fits), allow).expect("判定").is_some());
    }
}
