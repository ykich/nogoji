//! 空白で区切った並びが英語の文か（Python の `romaji_full_segment.looks_like_english_phrase`）。
//!
//! 英単語とみなすのは `ENGLISH_FUNCTION_WORDS` と、extra_word が認める `MIN_EXTRA_WORD_CHARS` 字以上の語。表の語は
//! 原則として数えない。次のどちらかなら英語の文:
//! - `MIN_ALL_ENGLISH_WORDS` 語以上で、すべての語が表の語か英単語で、英単語が1つ以上（go run main）。この規則でだけ、
//!   表のコマンドの語（run・make）を英単語に数える。助詞の綴りが1語でもあれば使わない。`ROMAJI_HOMOGRAPHS` は数えない
//! - he（`NEUTRAL_WORD`）を除いた語の半分より多くが英単語。表のコマンドの語は、表にない英単語が1つ以上あるときだけ
//!   数える。`ROMAJI_HOMOGRAPHS`（demo・made）は v9 と同じに英単語に数える（made some tea。ユーザー決定 Q6 = A）
//!
//! 語は小文字にして引く。2語以上の名前（表の「複数語」の節）は、名前全体を英単語の1語に数える。

use nogoji_core::ReadingError;

use super::chars::SPACE;
use super::sections::{bundled_sections, NAME_WORD_SEPARATOR};
use super::segment::{is_function_word, ExtraWord, MIN_EXTRA_WORD_CHARS};
use super::table::EnglishTable;

/// すべての語が表の語か英単語なら英語の文とみなす、最少の語の数
const MIN_ALL_ENGLISH_WORDS: usize = 3;
/// すべての語が英語の規則とコマンドの形で英単語として数えない、ローマ字の日本語の語でもある綴り（Sudachi が
/// 英単語とみなすもの）。半分より多いかの規則では英単語に数える（ユーザー決定 Q6 = A）
pub const ROMAJI_HOMOGRAPHS: [&str; 21] = [
    "demo", "made", "dame", "kite", "mate", "same", "name", "take", "mono", "ten", "pan", "men", "mama", "ato", "hate",
    "wake", "dare", "more", "home", "nose", "hide",
];
/// 助詞と同じ綴り。1語でもあれば、すべての語が英語の規則を使わない（github he push）
pub(super) const ROMAJI_PARTICLES: [&str; 16] = [
    "he", "e", "a", "i", "o", "ni", "to", "de", "wo", "ga", "no", "mo", "ka", "wa", "ya", "ha",
];
/// 半分より多いかの規則で、どちらにも数えない語（英単語でもある助詞の he。github he push）。`ROMAJI_HOMOGRAPHS` は
/// この規則では v9 と同じに英単語に数える（made some tea。ユーザー決定 Q6 = A、2026-11-25）
const NEUTRAL_WORD: &str = "he";

pub fn is_romaji_homograph(word: &str) -> bool {
    ROMAJI_HOMOGRAPHS.contains(&word)
}

fn is_command_word(word: &str) -> bool {
    bundled_sections().command_words.contains(word)
}

/// 語の単位: (語か名前の打ち方, 名前か)。
type Unit = (String, bool);

/// 空白で区切った並びが英語の文か（i made a demo site）。空白のない並びは偽。
pub fn looks_like_english_phrase(run: &str, table: &EnglishTable, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    looks_like_english_phrase_with(run, table, extra_word, &bundled_sections().multi_word_names)
}

/// `looks_like_english_phrase` の、2語以上の名前（打ち方 → 表記）を渡せるもの（利用者の名前を足した表など）。
pub fn looks_like_english_phrase_with(
    run: &str,
    table: &EnglishTable,
    extra_word: ExtraWord,
    names: &EnglishTable,
) -> Result<bool, ReadingError> {
    let words: Vec<String> = run
        .split(SPACE)
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().flat_map(char::to_lowercase).collect())
        .collect();
    if words.len() < 2 {
        return Ok(false);
    }
    let units = name_units(&words, names);
    if all_english(&units, table, extra_word)? {
        return Ok(true);
    }
    let counted: Vec<&Unit> = units.iter().filter(|(w, name)| *name || w != NEUTRAL_WORD).collect();
    let mut english = 0;
    for (word, name) in &counted {
        english += usize::from(*name || counts_as_english(word, table, extra_word)?);
    }
    if english > 0 {
        // 表にない英単語があるときだけ、コマンドの語も数える（make sense。commit shite push は数えない）
        english += counted.iter().filter(|(w, name)| !*name && is_command_word(w)).count();
    }
    Ok(english * 2 > counted.len() && !counted.is_empty())
}

/// 小文字の語の列を、語と2語以上の名前（`names` の打ち方）の単位に分ける。頭から順に、その位置で始まるいちばん長い
/// 名前を1単位にする（Python の `name_units`）。
pub fn name_units(words: &[String], names: &EnglishTable) -> Vec<Unit> {
    let mut keys: Vec<Vec<&str>> = names
        .entries()
        .map(|(key, _)| key.split(NAME_WORD_SEPARATOR).collect())
        .collect();
    keys.sort_by_key(|key| std::cmp::Reverse(key.len())); // 安定（同じ語の数は表の順）
    let mut units = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let rest = &words[index..];
        let key = keys
            .iter()
            .find(|key| key.len() <= rest.len() && key.iter().zip(rest).all(|(k, w)| *k == w.as_str()));
        match key {
            Some(key) => {
                units.push((key.join(" "), true));
                index += key.len();
            }
            None => {
                units.push((words[index].clone(), false));
                index += 1;
            }
        }
    }
    units
}

/// すべての語が英語の規則。表のコマンドの語は、ここでだけ英単語に数える。名前の単位は英単語の1語。
fn all_english(units: &[Unit], table: &EnglishTable, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    let has_particle = units
        .iter()
        .any(|(w, name)| !name && ROMAJI_PARTICLES.contains(&w.as_str()));
    if units.len() < MIN_ALL_ENGLISH_WORDS || has_particle {
        return Ok(false);
    }
    let mut english = Vec::with_capacity(units.len());
    for (word, name) in units {
        let counts = *name
            || (!is_romaji_homograph(word) && (is_command_word(word) || counts_as_english(word, table, extra_word)?));
        english.push(counts);
    }
    let all = units
        .iter()
        .zip(&english)
        .all(|((w, _), &is_english)| is_english || table.contains(w));
    Ok(english.iter().any(|&e| e) && all)
}

/// 表にない英単語か（英語の文かを見るとき）。表の語は数えない（コマンドの語は呼ぶ側で扱う）。
fn counts_as_english(word: &str, table: &EnglishTable, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    if table.contains(word) {
        return Ok(false);
    }
    if is_function_word(word) {
        return Ok(true);
    }
    match extra_word {
        Some(extra) if word.chars().count() >= MIN_EXTRA_WORD_CHARS => extra(word),
        _ => Ok(false),
    }
}
