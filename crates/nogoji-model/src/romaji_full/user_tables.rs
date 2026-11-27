//! 利用者の語（`user_words`）から、全文ローマ字の段階の各所に渡す表を作る（Python の
//! `RomajiFullFixer._use_user_words`・`romaji_full_runs.UserNameIndex`・`user_name_split`。ユーザー決定 Q3 = B、2026-11-25）。
//!
//! - 語の頭の語にくっついた続き（`user_name_split`）: 英字だけの語と記号の名前。いちばん先に見る（表の記号の名前より
//!   利用者の語が勝つ）。英字だけの語は `MIN_USER_SPLIT_CHARS` 字以上だけ（hitotoshite を Hi で切らない）
//! - 並びの中の語全体を英語に固定（`segment` の forced）: 英字だけの語と2語以上の名前
//! - 表と同じ鍵は利用者の表記が勝つ（分け方の表と、残す部分を探す表記に足す）。表にない語は分け方の表に足さない
//!   （語の一部 honokana の hono を英語にしない）
//! - 英語の文か・英単語らしいかでは表の語と同じに扱う。記号の名前の隣の空白は、表の記号の名前と同じに扱う
//!
//! 表は `base`（fixer に渡す表と同じもの）から作る。語がなければ、どの表も今までと同じものを使う（`None`）。

use std::collections::{BTreeSet, HashMap};

use nogoji_core::ReadingError;

use super::chars::{lower, to_string};
use super::name_split::{name_tail_allowed, NameSplit, NAME_FORBIDDEN_CHARS};
use super::runs::Spellings;
use super::sections::bundled_sections;
use super::symbol_index::{bundled_symbol_names, SymbolNames};
use super::table::{merge_tables, EnglishTable};
use super::tails::Context;
use super::user_words::{UserWords, WordKind};

/// 英字だけの利用者の語で、くっついた続きを切る最短の字数（短い語 Hi・Ki は語全体のときだけ当てる）
pub const MIN_USER_SPLIT_CHARS: usize = 4;

fn is_letters(key: &[char]) -> bool {
    !key.is_empty() && key.iter().all(char::is_ascii_alphabetic)
}

/// 利用者の語（鍵 → 正しい表記。英字だけの語と記号の名前）を、鍵の長さで引けるようにしたもの（Python の `UserNameIndex`）。
#[derive(Clone, Default)]
pub struct UserNameIndex {
    names: HashMap<Vec<char>, String>,
    /// 続きを切る鍵の長さ（記号の名前と、`MIN_USER_SPLIT_CHARS` 字以上の英字だけの語）。長い順
    sizes: Vec<usize>,
    symbols: SymbolNames,
}

impl UserNameIndex {
    pub fn new<'k>(names: impl IntoIterator<Item = (&'k str, &'k str)>) -> Self {
        let names: HashMap<Vec<char>, String> = names
            .into_iter()
            .map(|(key, spelling)| (key.chars().collect(), spelling.to_string()))
            .collect();
        let sizes: BTreeSet<usize> = names
            .keys()
            .filter(|key| !is_letters(key) || key.len() >= MIN_USER_SPLIT_CHARS)
            .map(Vec::len)
            .collect();
        let symbol_keys: Vec<String> = names
            .keys()
            .filter(|key| !is_letters(key))
            .map(|key| to_string(key))
            .collect();
        Self {
            names,
            sizes: sizes.into_iter().rev().collect(),
            symbols: SymbolNames::new(symbol_keys.iter().map(String::as_str)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// 語（小文字）の頭にあって、語より短い鍵。長い順。
    fn prefixes<'s>(&'s self, lowered: &'s [char]) -> impl Iterator<Item = (&'s [char], &'s str)> + 's {
        self.sizes.iter().filter_map(move |&size| {
            let prefix = lowered.get(..size).filter(|_| size < lowered.len())?;
            let spelling = self.names.get(prefix)?;
            (!is_letters(prefix) || size >= MIN_USER_SPLIT_CHARS).then_some((prefix, spelling.as_str()))
        })
    }

    /// 語が利用者の記号の名前（大文字・小文字を問わない）で始まるか（名前そのものも含む）。
    pub fn starts_with_symbol_name(&self, token: &[char]) -> bool {
        self.symbols.starts_any(&lower(token))
    }
}

/// 語の頭の利用者の語（大文字・小文字を問わない）のあとに、ローマ字の続きがくっついていれば切れ目（Python の
/// `user_name_split`）。続きの条件は記号の名前と同じ。長い鍵から試す。打ち方が表記と違えば（hono・HONO）respelling に
/// 表記を入れる。語に URL・パスの字か "_" があるか、ASCII でない語は `None`。
pub(super) fn user_name_split_with(
    context: &Context,
    index: &UserNameIndex,
) -> Result<Option<NameSplit>, ReadingError> {
    let token = context.token;
    if !token.iter().all(char::is_ascii) || token.iter().any(|&ch| NAME_FORBIDDEN_CHARS.contains(ch)) {
        return Ok(None);
    }
    let lowered = lower(token);
    for (key, spelling) in index.prefixes(&lowered) {
        if name_tail_allowed(context, &token[key.len()..])? {
            let typed = to_string(&token[..key.len()]);
            return Ok(Some(NameSplit::known(
                key.len(),
                (typed != spelling).then(|| spelling.to_string()),
            )));
        }
    }
    Ok(None)
}

/// 利用者の語から作った、段階の各所に渡す表。`None` の表は今までと同じもの（`base` か同梱の節）を使う。
#[derive(Clone, Default)]
pub struct UserWordTables {
    /// 分け方の表（`base` に、`base` と同じ鍵の英字だけの語の表記を重ねたもの）
    segment_table: Option<EnglishTable>,
    /// 残す部分を探す表記（`base` の表記と、重ねた表記）
    spellings: Option<Spellings>,
    run_names: Option<UserNameIndex>,
    /// 並びの中の語全体を英語に固定する語（英字だけの語、次に2語以上の名前）
    forced: Option<EnglishTable>,
    /// 英語の文かを見る表（`base` と英字だけの語）
    phrase_table: Option<EnglishTable>,
    /// 英語の文かを見る2語以上の名前（同梱の「複数語」の節と利用者の名前）
    phrase_names: Option<EnglishTable>,
    /// 記号の名前の隣の空白を消すかを見る名前（同梱の「記号」の節と利用者の記号の名前）
    symbol_names: Option<SymbolNames>,
    /// 英字だけの語の鍵（英単語らしいか）
    user_keys: BTreeSet<String>,
    entries: usize,
}

impl UserWordTables {
    /// `base` は fixer に渡す表（アプリでは同梱の表）。
    pub fn new(words: &UserWords, base: &EnglishTable) -> Self {
        if words.is_empty() {
            return Self::default();
        }
        let plain: Vec<(&str, &str)> = words.of_kind(WordKind::Plain).collect();
        let multi: Vec<(&str, &str)> = words.of_kind(WordKind::MultiWord).collect();
        let symbol: Vec<(&str, &str)> = words.of_kind(WordKind::Symbol).collect();
        let overrides = EnglishTable::from_pairs(plain.iter().copied().filter(|(key, _)| base.contains(key)));
        let sections = bundled_sections();
        let merged = |base: &EnglishTable, extra: &[(&str, &str)]| {
            (!extra.is_empty()).then(|| merge_tables(base, &EnglishTable::from_pairs(extra.iter().copied())))
        };
        let run_names = UserNameIndex::new(plain.iter().chain(&symbol).copied());
        let forced = EnglishTable::from_pairs(plain.iter().chain(&multi).copied());
        Self {
            segment_table: (!overrides.is_empty()).then(|| merge_tables(base, &overrides)),
            spellings: (!overrides.is_empty())
                .then(|| base.spellings().into_iter().chain(overrides.spellings()).collect()),
            run_names: (!run_names.is_empty()).then_some(run_names),
            forced: (!forced.is_empty()).then_some(forced),
            phrase_table: merged(base, &plain),
            phrase_names: merged(&sections.multi_word_names, &multi),
            symbol_names: merged(&sections.symbol_names, &symbol).map(|names| SymbolNames::from_table(&names)),
            user_keys: plain.iter().map(|(key, _)| key.to_string()).collect(),
            entries: words.len(),
        }
    }

    /// 利用者の語の数。
    pub fn len(&self) -> usize {
        self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    pub fn segment_table<'t>(&'t self, base: &'t EnglishTable) -> &'t EnglishTable {
        self.segment_table.as_ref().unwrap_or(base)
    }

    pub fn spellings(&self, base: &EnglishTable) -> Spellings {
        self.spellings.clone().unwrap_or_else(|| base.spellings())
    }

    pub fn run_names(&self) -> Option<&UserNameIndex> {
        self.run_names.as_ref()
    }

    pub fn forced(&self) -> Option<&EnglishTable> {
        self.forced.as_ref()
    }

    pub fn phrase_table<'t>(&'t self, base: &'t EnglishTable) -> &'t EnglishTable {
        self.phrase_table.as_ref().unwrap_or(base)
    }

    pub fn phrase_names(&self) -> &EnglishTable {
        self.phrase_names
            .as_ref()
            .unwrap_or(&bundled_sections().multi_word_names)
    }

    pub fn symbol_names(&self) -> &SymbolNames {
        self.symbol_names.as_ref().unwrap_or_else(|| bundled_symbol_names())
    }

    pub fn user_keys(&self) -> &BTreeSet<String> {
        &self.user_keys
    }
}

#[cfg(test)]
mod tests;
