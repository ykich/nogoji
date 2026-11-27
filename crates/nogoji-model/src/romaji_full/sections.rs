//! 英単語の表の節（Python の `english_words.parse_sections`・`parse_symbol_names`・`parse_multi_word_names`）。
//!
//! 節は "# [名前] …" の行で始まり、"# [/名前]" の行で終わる（名前の前後の空白は除く）。印のない注釈の行では節は
//! 変わらない。終わりの印の後の行は、どの節にも入らない。知らない名前・空の節・終わらない節・入れ子・表にない語はエラー。
//!
//! - 「ツール」（コマンドとして打つ道具の名前。git・docker）と「コマンド」（run・pull）: 表の語。節は表記を変えない
//! - 「記号」（next.js → Next.js）と「複数語」（google drive → Google Drive）: 表（`parse_table`）には入らない
//!
//! 節の集まりは同梱の表のものだけを使う（Python のモジュールの変数と同じ。呼ぶ側が渡す表には関わらない）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use nogoji_core::pytext::is_space;

use super::table::{
    bundled_table, fields, parse_table, rows, split_lines, EnglishTable, PairsBuilder, TableError, BUNDLED_TSV,
    COMMENT_PREFIX,
};

pub const TOOL_SECTION: &str = "ツール";
pub const COMMAND_SECTION: &str = "コマンド";
pub const SYMBOL_SECTION: &str = "記号";
pub const MULTI_WORD_SECTION: &str = "複数語";
const KNOWN_SECTIONS: [&str; 4] = [TOOL_SECTION, COMMAND_SECTION, SYMBOL_SECTION, MULTI_WORD_SECTION];
/// 行が表（`parse_table`）に入らない節
pub(super) const SEPARATE_SECTIONS: [&str; 2] = [SYMBOL_SECTION, MULTI_WORD_SECTION];
/// 「記号」の節の打ち方に使える、英字・数字でない字
const SYMBOL_KEY_CHARS: &str = ".-+#";
/// 「複数語」の名前の語の区切り
pub const NAME_WORD_SEPARATOR: char = ' ';
const SEPARATOR: char = '\t';
const MARKER_START: char = '[';
const MARKER_END: char = ']';
const MARKER_CLOSE: char = '/';

/// 表の語のうち、打ったままローマ字としてもすべて読めるもの（Python の `ROMAJI_READABLE_KEYS`）。
/// 表と食い違えば試験（`romaji_readable_keys_are_listed`）が落ちる。
pub const ROMAJI_READABLE_KEYS: [&str; 62] = [
    "adobe",
    "ai",
    "amazon",
    "anaconda",
    "apache",
    "api",
    "asana",
    "azure",
    "bun",
    "canva",
    "ci",
    "codepen",
    "conda",
    "data",
    "debian",
    "fedora",
    "firebase",
    "gemini",
    "generate",
    "go",
    "heroku",
    "huawei",
    "image",
    "info",
    "issue",
    "java",
    "jira",
    "kibana",
    "kintone",
    "main",
    "make",
    "maven",
    "metabase",
    "mine",
    "mocha",
    "nintendo",
    "note",
    "notion",
    "nvidia",
    "onenote",
    "openai",
    "page",
    "qa",
    "qiita",
    "rebase",
    "remote",
    "remove",
    "run",
    "safari",
    "seo",
    "site",
    "supabase",
    "tauri",
    "ubuntu",
    "ui",
    "vite",
    "vue",
    "wifi",
    "wikipedia",
    "yahoo",
    "youtube",
    "zenn",
];

/// 節の印の行（Python の `SECTION_MARKER`: `^#\s*\[(/?)([^\]]+)\]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    pub(super) closing: bool,
    /// 前後の空白を除いた名前
    pub(super) name: String,
}

/// 行（前後の空白は除いたもの）が節の印なら、その印。
pub(super) fn section_marker(line: &str) -> Option<Marker> {
    let rest = line.strip_prefix(COMMENT_PREFIX)?.trim_start_matches(is_space);
    let rest = rest.strip_prefix(MARKER_START)?;
    let (closing, body) = match rest.strip_prefix(MARKER_CLOSE) {
        // "/" のあとに名前の字がなければ、"/" を名前にする（正規表現の後戻りと同じ）
        Some(body) if !body.starts_with(MARKER_END) && body.contains(MARKER_END) => (true, body),
        _ => (false, rest),
    };
    let end = body.find(MARKER_END).filter(|&end| end > 0)?;
    Some(Marker {
        closing,
        name: body[..end].trim_matches(is_space).to_string(),
    })
}

/// 節ごとの打ち方。形が違えばエラー（黙って読み飛ばさない）。`table` は表（`parse_table`）の語。
pub fn parse_sections(text: &str, table: &EnglishTable) -> Result<BTreeMap<String, BTreeSet<String>>, TableError> {
    let mut sections: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for (number, raw) in split_lines(text).into_iter().enumerate() {
        let line_number = number + 1;
        let line = raw.trim_matches(is_space);
        if let Some(marker) = section_marker(line) {
            current = read_marker(line_number, marker, current, &mut sections)?;
            continue;
        }
        let Some(section) = current.as_deref() else {
            continue;
        };
        if line.is_empty() || line.starts_with(COMMENT_PREFIX) {
            continue;
        }
        let key = line.split(SEPARATOR).next().unwrap_or_default();
        // 記号・複数語の節の語は parse_symbol_names・parse_multi_word_names が確かめる
        if !table.contains(key) && !SEPARATE_SECTIONS.contains(&section) {
            return Err(TableError::SectionWordNotInTable {
                line: line_number,
                section: section.to_string(),
                key: key.to_string(),
            });
        }
        sections.entry(section.to_string()).or_default().insert(key.to_string());
    }
    match current {
        Some(name) => Err(TableError::UnclosedSection { name }),
        None => Ok(sections),
    }
}

/// 印の行を1つ読む。新しい今の節（終わりの印なら `None`）を返す。
fn read_marker(
    line: usize,
    marker: Marker,
    current: Option<String>,
    sections: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<Option<String>, TableError> {
    let name = marker.name;
    if !KNOWN_SECTIONS.contains(&name.as_str()) {
        return Err(TableError::UnknownSection { line, name });
    }
    if marker.closing {
        if current.as_deref() != Some(name.as_str()) {
            return Err(TableError::SectionEndMismatch { line, name, current });
        }
        if sections.get(&name).map_or(true, BTreeSet::is_empty) {
            return Err(TableError::EmptySection { line, name });
        }
        return Ok(None);
    }
    if let Some(current) = current {
        return Err(TableError::NestedSection { line, current, name });
    }
    if sections.contains_key(&name) {
        return Err(TableError::DuplicateSection { line, name });
    }
    sections.insert(name.clone(), BTreeSet::new());
    Ok(Some(name))
}

/// 「記号」の節の語（打ち方 → 正しい表記。入れた順）。打ち方は小文字・数字・`SYMBOL_KEY_CHARS` で、英字を1字以上と、
/// 英字でない字を1字以上含む。"-" で始まらず、"." "-" で終わらず、".." "--" を含まない。
pub fn parse_symbol_names(text: &str) -> Result<EnglishTable, TableError> {
    let mut names = PairsBuilder::default();
    for (line, row) in rows(text, Some(SYMBOL_SECTION)) {
        let (key, spelling) = fields(line, row)?;
        if !is_symbol_key(key) {
            return Err(TableError::InvalidSymbolKey {
                line,
                key: key.to_string(),
            });
        }
        names.add(line, key, spelling)?;
    }
    Ok(names.build())
}

pub(super) fn is_symbol_key(key: &str) -> bool {
    let allowed = key
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || SYMBOL_KEY_CHARS.contains(ch));
    let has_letter = key.chars().any(|ch| ch.is_ascii_lowercase());
    let only_letters = key.chars().all(|ch| ch.is_ascii_lowercase());
    let malformed = key.starts_with('-') || key.ends_with(['.', '-']) || key.contains("..") || key.contains("--");
    allowed && has_letter && !only_letters && !malformed
}

/// 「複数語」の節の名前（打ち方 → 正しい表記。入れた順）。打ち方は小文字の語を空白1つで2語以上、表記は英字の語を
/// 空白1つで2語以上で、表記を小文字にすると打ち方。
pub fn parse_multi_word_names(text: &str) -> Result<EnglishTable, TableError> {
    let mut names = PairsBuilder::default();
    for (line, row) in rows(text, Some(MULTI_WORD_SECTION)) {
        let (key, spelling) = fields(line, row)?;
        let lowercase = |word: &str| word.chars().all(|ch| ch.is_ascii_lowercase());
        if !is_name_of_words(key, lowercase)
            || !is_name_of_words(spelling, |word| word.chars().all(|ch| ch.is_ascii_alphabetic()))
        {
            return Err(TableError::InvalidMultiWordName {
                line,
                key: key.to_string(),
                spelling: spelling.to_string(),
            });
        }
        names.add(line, key, spelling)?;
    }
    Ok(names.build())
}

/// 空でない語を空白1つでつないだ2語以上で、語がすべて `word_ok` か。
fn is_name_of_words(text: &str, word_ok: impl Fn(&str) -> bool) -> bool {
    let words: Vec<&str> = text.split(NAME_WORD_SEPARATOR).collect();
    words.len() >= 2 && words.iter().all(|word| !word.is_empty() && word_ok(word))
}

/// 同梱の表の節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledSections {
    /// 「ツール」の節: コマンドとして打つ道具の名前（git・docker）
    pub tool_names: BTreeSet<String>,
    /// 「コマンド」の節: 英語の文かを見るとき英単語として数える表の語（run・pull）
    pub command_words: BTreeSet<String>,
    /// 「記号」の節: 記号・数字を含む名前（next.js → Next.js）
    pub symbol_names: EnglishTable,
    /// 「複数語」の節: 2語以上の名前（google drive → Google Drive）
    pub multi_word_names: EnglishTable,
}

/// 同梱の表の節。壊れていればパニックする（同梱の表は試験で確かめてある）。
pub fn bundled_sections() -> &'static BundledSections {
    static SECTIONS: OnceLock<BundledSections> = OnceLock::new();
    SECTIONS.get_or_init(|| {
        let mut sections =
            parse_sections(BUNDLED_TSV, bundled_table()).expect("同梱の english_words.tsv の節の形が正しくない");
        BundledSections {
            tool_names: sections.remove(TOOL_SECTION).unwrap_or_default(),
            command_words: sections.remove(COMMAND_SECTION).unwrap_or_default(),
            symbol_names: parse_symbol_names(BUNDLED_TSV).expect("同梱の english_words.tsv の記号の節が正しくない"),
            multi_word_names: parse_multi_word_names(BUNDLED_TSV)
                .expect("同梱の english_words.tsv の複数語の節が正しくない"),
        }
    })
}

/// 同梱の表を、節まで確かめて読む（試験用。パニックしない）。
pub fn check_bundled() -> Result<(), TableError> {
    let table = parse_table(BUNDLED_TSV)?;
    parse_sections(BUNDLED_TSV, &table)?;
    parse_symbol_names(BUNDLED_TSV)?;
    parse_multi_word_names(BUNDLED_TSV)?;
    Ok(())
}

#[cfg(test)]
mod tests;
