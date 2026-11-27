//! 利用者の語の表（ユーザー辞書）を読む。モデルを使わない。Python の `eval/nogoji_eval/user_words.py` と同じ決まり。
//!
//! ファイルの形（ユーザー決定 Q4、2026-11-25）:
//! - UTF-8 のテキスト。1行に1語を、正しい表記で書く（Zenn、Hono、Hono Router、Hono.js）
//! - "#" で始まる行と空行は読み飛ばす。行の前後の空白（Python の `str.strip`）は除く。先頭の BOM も1つ除く
//! - 行は "\n" だけで区切る（"\r" は行の後ろの空白として除かれる）。行の番号は 1 から
//! - 打ち方（鍵）は表記を小文字にしたもの。同じ鍵が2回出たら、最初の行を使う（後の行は `Duplicate`）
//! - 書ける語は3つの形: 英字だけの語（Zenn）、英字だけの語を空白1つでつないだ2語以上（Hono Router）、
//!   記号・数字を含む名前（表の「記号」の節と同じ字の決まり: Hono.js、Vue3）
//!
//! 上限: 語は `MAX_ENTRIES` 個まで、1語は `MAX_ENTRY_CHARS` 字まで。`MIN_ENTRY_CHARS` 字より短い語と、助詞と同じ
//! 綴りの語（de・kara）は飛ばす。Python にない上限（アプリの守り）: ファイルは `MAX_FILE_BYTES` バイトまで
//! （超えたら読まずに `UserWordsError::TooLarge`）、飛ばした行の記録は `MAX_RECORDED_SKIPS` 件まで
//! （数は `skipped_count` で全部数える）。
//!
//! 飛ばした行は (行番号, 理由) だけを残す。行の中身は残さない（アプリの記録に利用者の文を出さない）。`Debug` も
//! 語の数だけを出す。どんな中身でもパニックしない（不正な UTF-8 は置き換えの字になり、その行は `BadChars` で飛ぶ）。

use std::collections::HashSet;
use std::fmt;

use nogoji_core::pytext::is_space;
use thiserror::Error;

use super::chars::PARTICLES;
use super::phrase::ROMAJI_PARTICLES;
use super::sections::{is_symbol_key, NAME_WORD_SEPARATOR};

/// 語の数の上限（超えた行は `OverLimit`）
pub const MAX_ENTRIES: usize = 2000;
/// 1語の字数の上限
pub const MAX_ENTRY_CHARS: usize = 64;
/// 1語の字数の下限
pub const MIN_ENTRY_CHARS: usize = 2;
/// ファイルの大きさの上限（バイト。Python にない、アプリの守り）
pub const MAX_FILE_BYTES: usize = 256 * 1024;
/// 飛ばした行を記録する上限（Python にない。数は全部数える）
pub const MAX_RECORDED_SKIPS: usize = 100;
const COMMENT_PREFIX: char = '#';
const BYTE_ORDER_MARK: char = '\u{feff}';
const LINE_BREAK: char = '\n';

/// 行を飛ばした理由（Python の `SkipReason`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// `MAX_ENTRY_CHARS` 字より長い
    TooLong,
    /// `MIN_ENTRY_CHARS` 字より短い
    TooShort,
    /// 3つの形のどれでもない（使えない字・空白の数・記号の位置）
    BadChars,
    /// 助詞と同じ綴り
    Particle,
    /// 同じ鍵がもう出ている
    Duplicate,
    /// `MAX_ENTRIES` 個を超えた
    OverLimit,
}

impl SkipReason {
    /// Python の値と同じ名前（too-long など）。
    pub fn as_str(self) -> &'static str {
        match self {
            SkipReason::TooLong => "too-long",
            SkipReason::TooShort => "too-short",
            SkipReason::BadChars => "bad-chars",
            SkipReason::Particle => "particle",
            SkipReason::Duplicate => "duplicate",
            SkipReason::OverLimit => "over-limit",
        }
    }
}

/// 飛ばした行。中身は持たない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedLine {
    /// 1 から数えた行番号（`parse_user_word_lines` では語の番号）
    pub line: usize,
    pub reason: SkipReason,
}

/// 語の形（`UserWords::kind_of`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordKind {
    /// 英字だけの1語（Zenn）
    Plain,
    /// 2語以上の名前（Hono Router）
    MultiWord,
    /// 記号・数字を含む名前（Hono.js）
    Symbol,
}

/// ファイルとして読めなかった（中身は含めない）。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UserWordsError {
    #[error("利用者の語のファイルが大きすぎる: {bytes} バイト（上限 {MAX_FILE_BYTES}）")]
    TooLarge { bytes: usize },
}

/// 読んだ語（鍵 → 正しい表記。書いた順）と、飛ばした行。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UserWords {
    entries: Vec<(String, String)>,
    skipped: Vec<SkippedLine>,
    skipped_count: usize,
}

impl fmt::Debug for UserWords {
    /// 語は出さない（記録に利用者の語が出ないように）。数だけ。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserWords")
            .field("entries", &self.entries.len())
            .field("skipped", &self.skipped_count)
            .finish()
    }
}

impl UserWords {
    /// (鍵, 正しい表記) を書いた順に。
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 記録した飛ばした行（`MAX_RECORDED_SKIPS` 件まで）。
    pub fn skipped(&self) -> &[SkippedLine] {
        &self.skipped
    }

    /// 飛ばした行の数（記録の上限を超えた分も数える）。
    pub fn skipped_count(&self) -> usize {
        self.skipped_count
    }

    /// 鍵の形（Python の `plain`・`multi_word`・`symbol` の分け方）。
    pub fn kind_of(key: &str) -> WordKind {
        if !key.is_empty() && key.chars().all(|ch| ch.is_ascii_alphabetic()) {
            WordKind::Plain
        } else if key.contains(NAME_WORD_SEPARATOR) {
            WordKind::MultiWord
        } else {
            WordKind::Symbol
        }
    }

    /// 形が `kind` の (鍵, 正しい表記)。書いた順。
    pub fn of_kind(&self, kind: WordKind) -> impl Iterator<Item = (&str, &str)> {
        self.entries().filter(move |(key, _)| Self::kind_of(key) == kind)
    }

    fn skip(&mut self, line: usize, reason: SkipReason) {
        self.skipped_count += 1;
        if self.skipped.len() < MAX_RECORDED_SKIPS {
            self.skipped.push(SkippedLine { line, reason });
        }
    }
}

/// ファイルの中身（バイト）を読む。`MAX_FILE_BYTES` より大きければ読まずにエラー。不正な UTF-8 は置き換えの字にする。
pub fn parse_user_words_bytes(bytes: &[u8]) -> Result<UserWords, UserWordsError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(UserWordsError::TooLarge { bytes: bytes.len() });
    }
    Ok(parse_user_words_text(&String::from_utf8_lossy(bytes)))
}

/// 文字列を中身として読む（Python の `load_user_words(str)`）。先頭の BOM を1つ除き、"\n" で行に分ける。
pub fn parse_user_words_text(text: &str) -> UserWords {
    let text = text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text);
    parse_user_word_lines(text.split(LINE_BREAK))
}

/// 行（または eval の行の user_words のような語の並び）を読む（Python の `parse_user_words`）。番号は 1 から。
pub fn parse_user_word_lines<'l>(lines: impl IntoIterator<Item = &'l str>) -> UserWords {
    let mut words = UserWords::default();
    let mut seen: HashSet<String> = HashSet::new();
    for (index, raw) in lines.into_iter().enumerate() {
        let number = index + 1;
        let entry = raw.trim_matches(is_space);
        if entry.is_empty() || entry.starts_with(COMMENT_PREFIX) {
            continue;
        }
        let key = entry.to_ascii_lowercase();
        let reason = entry_problem(entry, &key)
            .or_else(|| seen.contains(&key).then_some(SkipReason::Duplicate))
            .or_else(|| (words.entries.len() >= MAX_ENTRIES).then_some(SkipReason::OverLimit));
        match reason {
            Some(reason) => words.skip(number, reason),
            None => {
                seen.insert(key.clone());
                words.entries.push((key, entry.to_string()));
            }
        }
    }
    words
}

/// 語が使えない理由（使えれば `None`）。`key` は語を小文字にしたもの。
fn entry_problem(entry: &str, key: &str) -> Option<SkipReason> {
    let length = entry.chars().count();
    if length > MAX_ENTRY_CHARS {
        return Some(SkipReason::TooLong);
    }
    if length < MIN_ENTRY_CHARS {
        return Some(SkipReason::TooShort);
    }
    if !entry.is_ascii() || !has_valid_form(entry, key) {
        return Some(SkipReason::BadChars);
    }
    let particle = PARTICLES.contains(&key) || ROMAJI_PARTICLES.contains(&key);
    particle.then_some(SkipReason::Particle)
}

/// 3つの形のどれか（`entry` は ASCII）。
fn has_valid_form(entry: &str, key: &str) -> bool {
    let letters = |word: &str| !word.is_empty() && word.chars().all(|ch| ch.is_ascii_alphabetic());
    if letters(entry) {
        return true;
    }
    let words: Vec<&str> = entry.split(NAME_WORD_SEPARATOR).collect();
    if words.len() >= 2 && words.iter().all(|word| letters(word)) {
        return true;
    }
    is_symbol_key(key)
}

#[cfg(test)]
mod tests;
