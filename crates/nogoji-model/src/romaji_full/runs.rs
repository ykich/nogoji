//! 文の中から、ローマ字として直す候補の並びを見つける。モデルを使わない。Python の `romaji_full_runs` と同じ。
//!
//! 語（token）: 英字（アクセント付きの英字を含む）・数字・"_./:@#$%&=+\\~-'" が続いたもの。
//! - 小文字・長音の "-"・"n'" だけの語は、そのまま並び
//! - 記号・アクセント付きの英字を含む語は、語ごと対象外。ただし語の末尾の "." は語に含めない
//! - 大文字・数字を含む語は、残す部分（大文字の英単語・数字の並び）を切り離せるときだけ、残りの小文字の部分を並びにする
//! - 頭の1字だけが大文字の語に、ローマ字の続きがくっついていれば語全体を並びにする（`has_glued_romaji_tail`）
//! - 大文字の語のあいだに小文字の助詞が挟まった語（ChatGPTtoClaudeno）は、助詞ごとに1つの並びにする
//!   （`caps_particle_parts`。2026-11-26。残す部分を探す前に見る。切れ目の条件は `splits::inner_particle_spans`）。
//!   助詞の並びの種類は `RunKind::MultiCaps`。最後の助詞のあとの語は今までの規則で見る
//! - 大文字の語が2つ以上くっつき、後ろにローマ字の続きがある語は、最後の大文字の語から並びにする（`multi_caps`。
//!   並びの種類 `RunKind::MultiCaps`。置き換えに大きい余裕が要る）。語の後ろの空白の向こうの語と、そのさらに後ろの語
//!   （GitHubActionsde CI wo の CI と wo）も見る
//! - 語の頭が記号の名前・ファイル名・版のある名前・"-" でつないだ名前で、そのあとにローマ字の続きがくっついた語は、
//!   名前のあとから並びにする（`name_split`。ほかの規則より先に見る。"-" でつないだ名前は名前の終わりを推し量るので
//!   `RunKind::MultiCaps`）。小文字の打ち方どおりの記号の名前は、続きを直すときだけ正しい表記にする
//!   （`find_run_spans_and_respellings` の表記）。語の頭が記号の名前なのに切れ目がなければ、語ごと対象外
//! - 語の中の "." は、両側が長いローマ字の語なら文の区切りとして語を分ける（`sentence_dots`）
//! - 半角空白1つで区切られた並びは、まとめて1つの並びにする
//! - URL・コードの中は対象外（`nogoji_core::protected_spans`）
//! - 母音の平仮名の直前の、1字だけの語の n（nえ）は並びにしない（Rust だけ。`is_lone_n_before_vowel_kana`。romaji 段階に任せる）

use std::collections::{BTreeMap, BTreeSet};

use nogoji_core::{overlaps_any, protected_spans, ReadingError, Span};

use super::chars::{
    is_ascii_alpha_word, is_capitalised_token, is_romaji_token, lower, starts_with_particle, to_string, SPACE,
};
use super::kana::is_readable;
use super::multi_caps::{lower_start_ends, multi_caps_run_with, MAX_MULTI_CAPS_CHARS};
use super::name_split::{name_split_with, starts_with_symbol_name, NameSplit};
use super::segment::ExtraWord;
use super::splits::inner_particle_spans;
use super::tails::{Context, SpellingIndex};
use super::user_tables::{user_name_split_with, UserNameIndex};
use crate::romaji::kana::VOWEL_KANA;

const IDENTIFIER_SYMBOLS: &str = "_./:@#$%&=+\\~-'";
/// アクセント付きの英字（naïve、señor）の範囲 À-ɏ
const LATIN_EXTENDED: (char, char) = ('\u{c0}', '\u{24f}');
const TRAILING_PERIOD: char = '.';
/// 母音の平仮名の直前で、1字だけの並びなら romaji 段階に任せる字（`is_lone_n_before_vowel_kana`）
const LONE_N: char = 'n';
const MIN_CAPS_WORD_CHARS: usize = 2;
pub const MIN_SPELLING_CHARS: usize = 3;
const MIN_PIECE_CHARS: usize = 2;
/// 数字や大文字の語の直前の小文字の部分を並びにする最短の字数。これより短い頭は識別子とみなす
const MIN_HEAD_CHARS: usize = 5;
/// 頭だけ大文字の語にくっついたローマ字の続きを、それだけで認める最短の字数
const MIN_GLUED_TAIL_CHARS: usize = 3;
/// 語の中にこの字があれば、URL・メール・パス・ホスト名とポートとみなして "." で分けない
pub(super) const PATH_CHARS: &str = "/@\\~:";
/// 語の中の "." で文を分けない、ファイルの拡張子（拡張子のあとにローマ字の続きがくっついたファイル名の切れ目にも使う）
pub(super) const FILE_EXTENSIONS: [&str; 17] = [
    "html", "md", "rs", "ts", "js", "py", "txt", "json", "toml", "yaml", "yml", "csv", "pdf", "png", "jpg", "log", "sh",
];
/// 語の最後の "." の後ろがこれなら、ドメイン名とみなして "." で分けない
const TOP_LEVEL_DOMAINS: [&str; 11] = ["com", "jp", "net", "org", "io", "dev", "app", "co", "go", "info", "me"];

/// 正しい表記の集まり。並びが決まった順なので、結果が実行ごとに変わらない。
pub type Spellings = BTreeSet<String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Digit,
    Word,
}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || (LATIN_EXTENDED.0..=LATIN_EXTENDED.1).contains(&ch) || IDENTIFIER_SYMBOLS.contains(ch)
}

/// 語（Python の `TOKEN_PATTERN.finditer`）の範囲。
fn tokens(chars: &[char]) -> Vec<Span> {
    let mut found = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if !is_token_char(chars[position]) {
            position += 1;
            continue;
        }
        let start = position;
        while position < chars.len() && is_token_char(chars[position]) {
            position += 1;
        }
        found.push(Span::new(start, position));
    }
    found
}

/// 語の末尾の "." を外した長さ（Python の `rstrip(".")`）。
fn without_trailing_periods(token: &[char]) -> &[char] {
    let end = token
        .iter()
        .rposition(|&ch| ch != TRAILING_PERIOD)
        .map_or(0, |last| last + 1);
    &token[..end]
}

/// 保護範囲に重ならない語ごとに、(語の開始位置, 末尾の "." を外した語) を返す。
fn unprotected_tokens(chars: &[char]) -> Vec<(usize, &[char])> {
    let protected = protected_spans(&to_string(chars));
    tokens(chars)
        .into_iter()
        .filter(|span| !overlaps_any(*span, &protected))
        .map(|span| (span.start, without_trailing_periods(&chars[span.start..span.end])))
        .collect()
}

/// 並びの種類（Python の `ROMAJI_KIND`・`MULTI_CAPS_KIND`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Romaji,
    /// 大文字の語がくっついた語から来た並び（置き換えに `MULTI_CAPS_MIN_MARGIN` 以上の余裕が要る）
    MultiCaps,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RunKind::Romaji => "romaji",
            RunKind::MultiCaps => "multi_caps",
        }
    }
}

/// 並び1つ（Python の `RunSpan`）。まとめた並びの種類は、最初の語の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunSpan {
    pub start: usize,
    pub end: usize,
    pub kind: RunKind,
}

/// 並びの始まり → その直前の記号の名前の正しい表記（Python の `name_respellings`）。
pub type Respellings = BTreeMap<usize, String>;

/// ローマ字として扱う並びの範囲。空白1つで区切られた語はまとめる。種類も要るときは `find_run_spans`。
///
/// `english_word` は、大文字の語がくっついた語と名前のあとの続きで、語が英単語かを見る関数（`None` なら見ない）。
pub fn find_runs(chars: &[char], spellings: &Spellings, english_word: ExtraWord) -> Result<Vec<Span>, ReadingError> {
    Ok(find_run_spans(chars, spellings, english_word)?
        .into_iter()
        .map(|run| Span::new(run.start, run.end))
        .collect())
}

/// `find_runs` の並びと、その種類。
pub fn find_run_spans(
    chars: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
) -> Result<Vec<RunSpan>, ReadingError> {
    Ok(find_run_spans_and_respellings(chars, spellings, english_word)?.0)
}

/// `find_run_spans` の並びと、記号の名前の表記を、語を1回だけ見て返す（Python の `_scan`）。
pub fn find_run_spans_and_respellings(
    chars: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
) -> Result<(Vec<RunSpan>, Respellings), ReadingError> {
    find_run_spans_and_respellings_with(chars, spellings, english_word, None)
}

/// `find_run_spans_and_respellings` に、利用者の語（英字だけの語と記号の名前。`user_tables::UserNameIndex`）を足したもの。
///
/// 語の頭が利用者の語で、そのあとに記号の名前と同じ条件の続きがくっついていれば（zennnokiji）、語を並びの外に残し、
/// 続きを並びにする。いちばん先に見る（表の記号の名前より利用者の語が勝つ）。打ち方が表記と違えば表記にする。
/// 語が利用者の記号の名前で始まるのに切れ目がなければ、語ごと対象外。`None` か空なら今までどおり。
pub fn find_run_spans_and_respellings_with(
    chars: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
    user_names: Option<&UserNameIndex>,
) -> Result<(Vec<RunSpan>, Respellings), ReadingError> {
    let user_names = user_names.filter(|index| !index.is_empty());
    let index = SpellingIndex::new(spellings);
    let mut words: Vec<RunSpan> = Vec::new();
    let mut respellings = Respellings::new();
    for (offset, token) in unprotected_tokens(chars) {
        let following = following_word(chars, offset + token.len());
        let second = second_word(chars, offset + token.len(), following.as_deref());
        let context = Context {
            token,
            index: &index,
            english_word,
            following_word: following.as_deref(),
            second_word: second.as_deref(),
        };
        if let Some(split) = token_name_split(&context, user_names)? {
            // 利用者の語・記号の名前・ファイル名などのあとの続き（ほかの規則より先に見る）
            words.push(span(offset + split.end, offset + token.len(), split_kind(&split)));
            if let Some(respelling) = split.respelling {
                respellings.insert(offset + split.end, respelling);
            }
            continue;
        }
        if starts_with_symbol_name(token) || user_names.is_some_and(|names| names.starts_with_symbol_name(token)) {
            // 名前の中を、ほかの規則で切らない（gpt-4owa の owa、wi-fino。利用者の記号の名前も。英字だけの利用者の語は
            // 見ない: honokana は今までどおり並び）
            continue;
        }
        for (part_start, part) in split_at_sentence_dots(token) {
            let last = part_start + part.len() == token.len();
            let context = Context {
                token: part,
                following_word: if last { following.as_deref() } else { None },
                second_word: if last { second.as_deref() } else { None },
                ..context
            };
            let base = offset + part_start;
            let parts = token_parts(&context, spellings)?;
            words.extend(parts.into_iter().map(|p| span(base + p.start, base + p.end, p.kind)));
        }
    }
    let runs = merge_spaced(chars, words)
        .into_iter()
        .filter(|run| !is_lone_n_before_vowel_kana(chars, run))
        .collect();
    Ok((runs, respellings))
}

/// 母音の平仮名の直前の、1字だけの語の n（「nえ」「問題nいです」）。Rust だけ（Python は「ん」と読む並びにする）。
///
/// この n は「ん」とも、右の母音と合わせた「ね」「な」の子音（子音だけ先に確定して母音が抜けた形）とも読める。
/// この段階は並びだけを見て「ん」と読むので並びにせず、右の仮名と合わせて「ん」と「ね」などを点数で比べる
/// romaji 段階（`romaji::vowel_rest` の母音を足す読み方）に任せる。
///
/// 見るのは、n だけで1つの語のとき（直前が語の字でない）だけ。語の続き（利用者の語・名前のあとの n）は今までどおり。
/// 全角の ｎ は、この段階の語の字ではないので、もとから並びにならない（romaji 段階が半角にして見る）。
fn is_lone_n_before_vowel_kana(chars: &[char], run: &RunSpan) -> bool {
    let whole_token = run.start == 0 || !is_token_char(chars[run.start - 1]);
    run.end == run.start + 1
        && chars[run.start] == LONE_N
        && whole_token
        && chars.get(run.end).is_some_and(|ch| VOWEL_KANA.contains(*ch))
}

/// 語の頭の名前のあとの続きの切れ目。利用者の語を先に見て、なければ表の記号の名前・ファイル名などを見る。
fn token_name_split(context: &Context, user_names: Option<&UserNameIndex>) -> Result<Option<NameSplit>, ReadingError> {
    if let Some(names) = user_names {
        if let Some(split) = user_name_split_with(context, names)? {
            return Ok(Some(split));
        }
    }
    name_split_with(context)
}

/// 名前のあとの続きの並びの種類（名前の終わりを推し量った "-" でつないだ名前なら `RunKind::MultiCaps`）。
fn split_kind(split: &NameSplit) -> RunKind {
    if split.guessed {
        RunKind::MultiCaps
    } else {
        RunKind::Romaji
    }
}

fn span(start: usize, end: usize, kind: RunKind) -> RunSpan {
    RunSpan { start, end, kind }
}

/// 半角空白1つで区切られた並びを、まとめて1つにする（種類は最初の語のもの）。
fn merge_spaced(chars: &[char], words: Vec<RunSpan>) -> Vec<RunSpan> {
    let mut runs: Vec<RunSpan> = Vec::new();
    for word in words {
        match runs.last_mut() {
            Some(last) if last.end + 1 == word.start && chars.get(last.end) == Some(&SPACE) => last.end = word.end,
            _ => runs.push(word),
        }
    }
    runs
}

/// `end` の後ろに空白1つがあれば、その後ろの語（文末の "." を除く。空のこともある）。
fn following_word(chars: &[char], end: usize) -> Option<String> {
    if chars.get(end) != Some(&SPACE) {
        return None;
    }
    let rest = &chars[end + 1..];
    let length = rest.iter().take_while(|&&ch| is_token_char(ch)).count();
    (length > 0).then(|| to_string(without_trailing_periods(&rest[..length])))
}

/// `end` の後ろの語（`following`）のさらに後ろに空白1つがあれば、その後ろの語（GitHubActionsde CI wo の wo）。
/// 位置は、文末の "." を外した後ろの語の字数で進める（Python の `_second_word`）。
fn second_word(chars: &[char], end: usize, following: Option<&str>) -> Option<String> {
    following.and_then(|word| following_word(chars, end + 1 + word.chars().count()))
}

/// 文の区切りとして語を分ける "." の位置（`split_at_sentence_dots` と同じ規則）。
pub fn sentence_dots(chars: &[char]) -> BTreeSet<usize> {
    unprotected_tokens(chars)
        .into_iter()
        .flat_map(|(offset, token)| sentence_dot_positions(token).into_iter().map(move |i| offset + i))
        .collect()
}

fn split_at_sentence_dots(token: &[char]) -> Vec<(usize, &[char])> {
    let mut parts = Vec::new();
    let mut start = 0;
    for position in sentence_dot_positions(token) {
        parts.push((start, &token[start..position]));
        start = position + 1;
    }
    parts.push((start, &token[start..]));
    parts.into_iter().filter(|(_, part)| !part.is_empty()).collect()
}

fn is_side_char(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch == '\'' || ch == '-'
}

fn is_long_romaji(side: &[char]) -> bool {
    side.len() >= MIN_HEAD_CHARS && is_readable(side)
}

/// 語の中の "." のうち、文の区切りとみなすもの（kimasune.modoriha の .）。
fn sentence_dot_positions(token: &[char]) -> Vec<usize> {
    if !token.contains(&TRAILING_PERIOD) || token.iter().any(|&ch| PATH_CHARS.contains(ch)) {
        return Vec::new();
    }
    let last_dot = token.iter().rposition(|&ch| ch == TRAILING_PERIOD).unwrap_or(0);
    let last_label = to_string(&lower(&token[last_dot + 1..]));
    if FILE_EXTENSIONS.contains(&last_label.as_str()) || TOP_LEVEL_DOMAINS.contains(&last_label.as_str()) {
        return Vec::new();
    }
    (0..token.len())
        .filter(|&position| token[position] == TRAILING_PERIOD)
        .filter(|&position| {
            let before_start = token[..position]
                .iter()
                .rposition(|&ch| !is_side_char(ch))
                .map_or(0, |i| i + 1);
            let after_len = token[position + 1..].iter().take_while(|&&ch| is_side_char(ch)).count();
            is_long_romaji(&token[before_start..position])
                && is_long_romaji(&token[position + 1..position + 1 + after_len])
        })
        .collect()
}

/// 語の中の、並びにする小文字の部分と、部分ごとの種類（Python の `_token_parts`。`multi_caps_run` と
/// `caps_particle_parts` の助詞から来たら `RunKind::MultiCaps`）。
fn token_parts(context: &Context, spellings: &Spellings) -> Result<Vec<RunSpan>, ReadingError> {
    let token = context.token;
    if is_romaji_token(token) {
        return Ok(vec![span(0, token.len(), RunKind::Romaji)]);
    }
    if !token.iter().all(char::is_ascii) {
        return Ok(Vec::new());
    }
    if let Some(inner) = caps_particle_parts_with(context, spellings)? {
        return Ok(inner); // 大文字の語のあいだの助詞（ChatGPTtoClaudeno）。ほかの規則より先に見る
    }
    let Some(kept) = kept_parts(token, spellings) else {
        // 頭だけが大文字の語（Vercelno…、Tanakasan）は語全体を並びにする。頭を英語で残す候補は segment が作る
        if is_capitalised_token(token) && has_glued_romaji_tail(token) {
            return Ok(vec![span(0, token.len(), RunKind::Romaji)]);
        }
        // 大文字の語が2つ以上くっついた語（NextAuthwo…）は、最後の大文字の語から並びにする
        let start = multi_caps_run_with(context)?;
        return Ok(start.map_or_else(Vec::new, |start| vec![span(start, token.len(), RunKind::MultiCaps)]));
    };
    let parts = kept_romaji_parts(token, &kept);
    Ok(parts.into_iter().map(|(a, b)| span(a, b, RunKind::Romaji)).collect())
}

/// 大文字の語のあいだに、小文字の助詞が挟まった語の並びと種類（Python の `caps_particle_parts`。2026-11-26）。
/// 当てはまらなければ `None`。
///
/// ChatGPTtoClaudeno → [to, no]、TypeScripttoGotoRustwotsukaeru → [to, to, wotsukaeru]、PowerPointnoSlideMaster → [no]。
/// 助詞の並びは `RunKind::MultiCaps`。最後の助詞のあとの語は、その語だけを今までの規則（`token_parts`）で見る。種類は
/// そのままだが、並びが最後の語の頭から始まる（Botwo。名前の終わりを推し量る）なら `RunKind::MultiCaps`。
/// 語は英字だけで、大文字か、小文字で始まる表の表記（iPhone）で始まり、`MAX_MULTI_CAPS_CHARS` 字まで。
/// `following_word` と `second_word` は、最後の語を見るときに使う。
pub fn caps_particle_parts(
    token: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
    following_word: Option<&str>,
    second_word: Option<&str>,
) -> Result<Option<Vec<RunSpan>>, ReadingError> {
    let index = SpellingIndex::new(spellings);
    let context = Context {
        token,
        index: &index,
        english_word,
        following_word,
        second_word,
    };
    caps_particle_parts_with(&context, spellings)
}

fn caps_particle_parts_with(context: &Context, spellings: &Spellings) -> Result<Option<Vec<RunSpan>>, ReadingError> {
    let token = context.token;
    // chars.rs の字の判定は ASCII でだけ Python の str.lower/isupper と同じなので、この ASCII の門は外さない
    if token.len() > MAX_MULTI_CAPS_CHARS || !is_ascii_alpha_word(token) {
        return Ok(None);
    }
    if !token[0].is_ascii_uppercase() && lower_start_ends(token, context.index).is_empty() {
        return Ok(None);
    }
    let parts = inner_particle_spans(token, context.index, context.english_word)?;
    let Some(&(_, last)) = parts.last() else {
        return Ok(None);
    };
    let rest_context = Context {
        token: &token[last..],
        ..*context
    };
    let rest = token_parts(&rest_context, spellings)?;
    // 最後の語が続きとくっついた並び（Botwo・Promiseha。英語の終わりを推し量る）は multi_caps の並び
    let glued = token[last].is_ascii_uppercase();
    let mut found: Vec<RunSpan> = parts.iter().map(|&(a, b)| span(a, b, RunKind::MultiCaps)).collect();
    found.extend(rest.into_iter().map(|p| {
        let kind = if p.start == 0 && glued {
            RunKind::MultiCaps
        } else {
            p.kind
        };
        span(last + p.start, last + p.end, kind)
    }));
    Ok(Some(found))
}

/// 残す部分（`kept_parts`）の間の、並びにする小文字の部分。
fn kept_romaji_parts(token: &[char], kept: &[(usize, usize, Kind)]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let (mut start, mut previous) = (0, None);
    let ends = kept.iter().map(|&(lo, hi, kind)| (lo, hi, Some(kind)));
    for (lo, hi, kind) in ends.chain([(token.len(), token.len(), None)]) {
        if start < lo {
            if !is_romaji_token(&token[start..lo]) {
                return Vec::new(); // 残す部分の間に、ローマ字でない字（記号など）がある
            }
            if piece_allowed(lo - start, previous, kind) {
                parts.push((start, lo));
            }
        }
        (start, previous) = (hi, kind);
    }
    parts
}

fn piece_allowed(length: usize, before: Option<Kind>, after: Option<Kind>) -> bool {
    if after.is_some() && length < MIN_HEAD_CHARS {
        return false; // 短い頭は識別子の頭（toJSON の to、sha256 の sha）
    }
    !((before.is_some() || after.is_some()) && length < MIN_PIECE_CHARS)
}

/// 頭だけ大文字の語に、ローマ字の続き（助詞・敬称で始まる）がくっついているか（Vercelno…、Tanakasanni）。
///
/// 頭は `MIN_SPELLING_CHARS` 字以上。続きが2字のときは、頭がローマ字として読めないときだけ。
pub fn has_glued_romaji_tail(token: &[char]) -> bool {
    (MIN_SPELLING_CHARS..token.len().saturating_sub(1)).any(|split| {
        let tail = &token[split..];
        if !starts_with_particle(token, split) || !is_romaji_token(tail) || !is_readable(tail) {
            return false;
        }
        tail.len() >= MIN_GLUED_TAIL_CHARS || !is_readable(&lower(&token[..split]))
    })
}

/// 大文字と数字をすべて覆う、残す部分の (開始, 終わり, 種類)。覆えない大文字があれば `None`。
fn kept_parts(token: &[char], spellings: &Spellings) -> Option<Vec<(usize, usize, Kind)>> {
    let mut covered = Vec::new();
    let mut position = 0;
    while position < token.len() {
        if token[position].is_ascii_digit() {
            let end = position + token[position..].iter().take_while(|ch| ch.is_ascii_digit()).count();
            covered.push((position, end, Kind::Digit));
            position = end;
        } else if token[position].is_ascii_uppercase() {
            let (start, end) = english_at(token, position, spellings)?;
            covered.push((start, end, Kind::Word));
            position = end;
        } else {
            position += 1;
        }
    }
    Some(merge_lowercase_heads(covered))
}

/// 表の表記が小文字で始まる（iPhone）とき、前の部分と重なることがあるので、重なりを捨てる。
fn merge_lowercase_heads(covered: Vec<(usize, usize, Kind)>) -> Vec<(usize, usize, Kind)> {
    let mut merged: Vec<(usize, usize, Kind)> = Vec::new();
    for span in covered {
        match merged.last_mut() {
            Some(last) if span.0 < last.1 => *last = (last.0, last.1.max(span.1), Kind::Word),
            _ => merged.push(span),
        }
    }
    merged
}

/// `position` の大文字を含む英単語。表の表記（最長）か、大文字が2字以上続く並び。
///
/// 同じ長さの表記が2つ以上合うときは、表記の並び（`Spellings` の順。文字列の大小）で先のもの、同じ表記なら左の位置。
/// Python は frozenset の順（実行ごとに変わる）で決まるので、この場合だけ結果が Python と違うことがある
/// （記録 tests/fixtures/romaji_full_golden.json は、この場合を除いて書き出す）。
fn english_at(token: &[char], position: usize, spellings: &Spellings) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for word in spellings {
        let word: Vec<char> = word.chars().collect();
        if word.len() < MIN_SPELLING_CHARS {
            continue;
        }
        for start in (position + 1).saturating_sub(word.len())..=position {
            let matches = token.len() >= start + word.len() && token[start..start + word.len()] == word[..];
            if matches && best.map_or(true, |(a, b)| word.len() > b - a) {
                best = Some((start, start + word.len()));
            }
        }
    }
    if best.is_some() {
        return best;
    }
    let end = position
        + token[position..]
            .iter()
            .take_while(|ch| ch.is_ascii_uppercase())
            .count();
    (end - position >= MIN_CAPS_WORD_CHARS).then_some((position, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs_of(text: &str) -> Vec<Span> {
        let chars: Vec<char> = text.chars().collect();
        find_runs(&chars, &Spellings::new(), None).expect("並び")
    }

    #[test]
    fn a_lone_n_before_a_vowel_kana_is_left_to_the_romaji_stage() {
        // 「nえ」の n は「ん」とも「ね」の子音とも読める。右の母音と合わせて比べる romaji 段階に任せる
        assert!(runs_of("nえ、駅前に").is_empty());
        assert!(runs_of("問題nいです").is_empty());
        // 子音の前の n、2字以上の並びは今までどおり
        assert_eq!(runs_of("nかな"), vec![Span::new(0, 1)]);
        assert_eq!(runs_of("zenzenいい"), vec![Span::new(0, 6)]);
    }

    #[test]
    fn only_a_whole_token_n_directly_before_a_vowel_kana_is_left() {
        // 空白をはさむと、母音の仮名の直前ではないので今までどおり並び
        assert_eq!(runs_of("n えき"), vec![Span::new(0, 1)]);
        // 全角の ｎ は、もとからこの段階の並びにならない
        assert!(runs_of("ｎえ、").is_empty());
        let chars: Vec<char> = "Slacknいれて".chars().collect();
        let continuation = RunSpan {
            start: 5,
            end: 6,
            kind: RunKind::Romaji,
        };
        // 語の続きの n（利用者の語・名前のあとの続き）は任せない。同梱の表ではこの形の並びはできないが、規則として固定する
        assert!(!is_lone_n_before_vowel_kana(&chars, &continuation));
        let chars: Vec<char> = "了解。nえ".chars().collect();
        let whole = RunSpan {
            start: 3,
            end: 4,
            kind: RunKind::Romaji,
        };
        assert!(is_lone_n_before_vowel_kana(&chars, &whole));
    }
}
