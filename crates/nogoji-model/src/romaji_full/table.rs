//! ローマ字の並びの中で英語として扱う語の表（小文字の打ち方 → 正しい表記）。Python の `english_words` と同じ。
//!
//! 表は english_words.tsv（タブ区切り: 小文字の打ち方、正しい表記）。Python の試作の表
//! （eval/nogoji_eval/english_words.tsv）と同じものを同梱し、試験（tests/romaji_full_golden.rs）で突き合わせる。
//!
//! 決まりごと: 打ち方は ASCII の小文字だけ、正しい表記は打ち方と大文字・小文字の違いしかない
//! （github → GitHub は可、github → ギットハブ は不可）。
//!
//! 節（"# [名前] …" から "# [/名前]" まで）は `sections`。「記号」「複数語」の節の行はこの表に入らない。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use nogoji_core::pytext::is_space;
use thiserror::Error;

use super::sections::{section_marker, SEPARATE_SECTIONS};

pub(super) const BUNDLED_TSV: &str = include_str!("english_words.tsv");
pub(super) const COMMENT_PREFIX: &str = "#";
const SEPARATOR: char = '\t';

/// 表の形が正しくない行（黙って読み飛ばさない）。行の番号は 1 から。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TableError {
    #[error("{line} 行目: タブ区切りの2列ではない: {text:?}")]
    NotTwoColumns { line: usize, text: String },
    #[error("{line} 行目: 打ち方は ASCII の小文字だけ: {key:?}")]
    InvalidKey { line: usize, key: String },
    #[error("{line} 行目: 正しい表記が打ち方と合わない: {key:?} → {spelling:?}")]
    SpellingMismatch { line: usize, key: String, spelling: String },
    #[error("{line} 行目: 同じ打ち方がもう出ている: {key:?}")]
    DuplicateKey { line: usize, key: String },
    #[error("{line} 行目: 知らない節の名前: {name:?}")]
    UnknownSection { line: usize, name: String },
    #[error("{line} 行目: 節 {name} の終わりの印だが、今の節は {}", .current.as_deref().unwrap_or("None"))]
    SectionEndMismatch {
        line: usize,
        name: String,
        current: Option<String>,
    },
    #[error("{line} 行目: 節 {name} が空")]
    EmptySection { line: usize, name: String },
    #[error("{line} 行目: 節 {current} の終わりの印より前に、節 {name} が始まった")]
    NestedSection { line: usize, current: String, name: String },
    #[error("{line} 行目: 節 {name} が2回出てきた")]
    DuplicateSection { line: usize, name: String },
    #[error("節 {name} の終わりの印（# [/{name}]）がない")]
    UnclosedSection { name: String },
    #[error("{line} 行目: 節 {section} の語が表にない: {key:?}")]
    SectionWordNotInTable { line: usize, section: String, key: String },
    #[error("{line} 行目: 記号の節の打ち方は、小文字・数字・\".-+#\" で、英字と英字でない字の両方を含む: {key:?}")]
    InvalidSymbolKey { line: usize, key: String },
    #[error("{line} 行目: 複数語の節は、英字の語を空白1つでつないだ2語以上（打ち方は小文字）: {key:?} → {spelling:?}")]
    InvalidMultiWordName { line: usize, key: String, spelling: String },
}

/// 英単語の表。入れた順を覚える（試験で Python の表と並びまで比べるため）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnglishTable {
    order: Vec<String>,
    spellings: HashMap<String, String>,
}

impl EnglishTable {
    /// (打ち方, 正しい表記) の並びから作る。後から出た同じ打ち方は、表記だけを入れ替える（Python の dict と同じ）。
    pub fn from_pairs<K: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (K, V)>) -> Self {
        let mut table = Self::default();
        for (key, spelling) in pairs {
            let key = key.into();
            if !table.spellings.contains_key(&key) {
                table.order.push(key.clone());
            }
            table.spellings.insert(key, spelling.into());
        }
        table
    }

    /// 打ち方の正しい表記（表になければ `None`）。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.spellings.get(key).map(String::as_str)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.spellings.contains_key(key)
    }

    /// (打ち方, 正しい表記) を入れた順に。
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.order
            .iter()
            .map(|key| (key.as_str(), self.spellings[key].as_str()))
    }

    /// 正しい表記の集まり（Python の `frozenset(table.values())`）。
    pub fn spellings(&self) -> BTreeSet<String> {
        self.spellings.values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// 表の文字列を読む（「記号」「複数語」の節の行は入れない）。形が正しくない行があればエラー。
pub fn parse_table(text: &str) -> Result<EnglishTable, TableError> {
    let mut table = PairsBuilder::default();
    for (line, row) in rows(text, None) {
        let (key, spelling) = fields(line, row)?;
        if key.is_empty() || !key.chars().all(|ch| ch.is_ascii_lowercase()) {
            return Err(TableError::InvalidKey {
                line,
                key: key.to_string(),
            });
        }
        table.add(line, key, spelling)?;
    }
    Ok(table.build())
}

/// (打ち方, 表記) を確かめながら入れる（Python の `_add`）。
#[derive(Default)]
pub(super) struct PairsBuilder {
    pairs: Vec<(String, String)>,
    seen: HashSet<String>,
}

impl PairsBuilder {
    pub(super) fn add(&mut self, line: usize, key: &str, spelling: &str) -> Result<(), TableError> {
        if spelling.to_lowercase() != key {
            return Err(TableError::SpellingMismatch {
                line,
                key: key.to_string(),
                spelling: spelling.to_string(),
            });
        }
        if !self.seen.insert(key.to_string()) {
            return Err(TableError::DuplicateKey {
                line,
                key: key.to_string(),
            });
        }
        self.pairs.push((key.to_string(), spelling.to_string()));
        Ok(())
    }

    pub(super) fn build(self) -> EnglishTable {
        EnglishTable::from_pairs(self.pairs)
    }
}

/// タブ区切りの2列（Python の `_fields`）。
pub(super) fn fields(line: usize, row: &str) -> Result<(&str, &str), TableError> {
    let fields: Vec<&str> = row.split(SEPARATOR).collect();
    match fields[..] {
        [key, spelling] => Ok((key, spelling)),
        _ => Err(TableError::NotTwoColumns {
            line,
            text: row.to_string(),
        }),
    }
}

/// 注釈・空行でない行の (行番号, 前後の空白を除いた行)。`section`（「記号」か「複数語」）ならその節の中の行だけ、
/// `None` なら両方の節の外の行だけ（Python の `_rows`。ほかの節の行は表に入る）。
pub(super) fn rows<'t>(text: &'t str, section: Option<&str>) -> Vec<(usize, &'t str)> {
    let mut current: Option<String> = None;
    let mut found = Vec::new();
    for (number, raw) in split_lines(text).into_iter().enumerate() {
        let line = raw.trim_matches(is_space);
        match section_marker(line) {
            Some(marker) if SEPARATE_SECTIONS.contains(&marker.name.as_str()) => {
                current = (!marker.closing).then_some(marker.name);
            }
            _ if !line.is_empty() && !line.starts_with(COMMENT_PREFIX) && current.as_deref() == section => {
                found.push((number + 1, line));
            }
            _ => {}
        }
    }
    found
}

/// Python の `str.splitlines()` と同じ区切り（\n・\r・\r\n・\v・\f・\x1c〜\x1e・\x85・\u2028・\u2029）。
pub(super) fn split_lines(text: &str) -> Vec<&str> {
    const BREAKS: [char; 10] = [
        '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
    ];
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if !BREAKS.contains(&ch) {
            continue;
        }
        lines.push(&text[start..index]);
        start = index + ch.len_utf8();
        if ch == '\r' && chars.peek().is_some_and(|&(_, next)| next == '\n') {
            chars.next();
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// 同梱の表。壊れていればパニックする（同梱の表は試験で確かめてある）。
pub fn bundled_table() -> &'static EnglishTable {
    static TABLE: OnceLock<EnglishTable> = OnceLock::new();
    TABLE.get_or_init(|| parse_table(BUNDLED_TSV).expect("同梱の english_words.tsv の形が正しくない"))
}

/// `base` に `user` を重ねた新しい表。同じ打ち方は `user` の表記を使う（Python の `merge_tables`）。
pub fn merge_tables(base: &EnglishTable, user: &EnglishTable) -> EnglishTable {
    EnglishTable::from_pairs(base.entries().chain(user.entries()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_like_python_splitlines() {
        assert_eq!(split_lines("a\r\nb\rc\u{2028}d\n"), ["a", "b", "c", "d"]);
        assert_eq!(split_lines(""), Vec::<&str>::new());
        assert_eq!(split_lines("a\n\nb"), ["a", "", "b"]);
        let table = parse_table("api\tAPI\r\ngithub\tGitHub").expect("表");
        assert_eq!(table.get("github"), Some("GitHub"));
    }
}
