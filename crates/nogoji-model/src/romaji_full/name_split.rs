//! 語の頭の名前と、くっついたローマ字の続きの切れ目（Python の `romaji_full_name_split`。2026-11-25、版のある名前と
//! "-" でつないだ名前は 2026-11-26）。
//!
//! Next.jsdetsukutta → 7、next.jsde → 7 と表記 "Next.js"、index.jswo（後ろに hiraku）→ 8、Python3.12de → 10、
//! python3.12de → 10 と表記 "Python3.12"、Coca-Colaga → 9（推し量った切れ目）。記号の名前・ファイル名・版のある名前・
//! "-" でつないだ名前の順に見る。続きの条件は `name_tail_allowed`（中で `tails::tail_allowed` を使う）。

use nogoji_core::ReadingError;

use super::chars::{is_romaji_token, is_upper_word, lower, starts_with_at, to_string, PARTICLES};
use super::runs::{Spellings, FILE_EXTENSIONS, PATH_CHARS};
use super::sections::bundled_sections;
use super::segment::{is_function_word, ExtraWord};
use super::splits::{hyphenated_name_split, versioned_name_split};
use super::symbol_index::bundled_symbol_names;
use super::tails::{
    head_ends_a_word, is_particle, tail_allowed, Context, SpellingIndex, TailRule, MIN_GLUED_TAIL_CHARS,
    MIN_TAIL_AFTER_PARTICLE,
};

/// 名前・ファイル名のあとの続きで、助詞のあとに要る最短の字数（大文字の語がくっついた語と同じ）
const MIN_SYMBOL_TAIL_AFTER_PARTICLE: usize = MIN_TAIL_AFTER_PARTICLE;
/// 続き全体がこれで語の後ろにローマ字の語がなければ、助詞だけでも認める文末の語
const SENTENCE_FINAL_TAILS: [&str; 7] = ["desu", "deshita", "deshou", "datta", "kara", "made", "dake"];
/// 語にこの字があれば、記号の名前・ファイル名として見ない（PATH_CHARS と "_"）
const UNDERSCORE: char = '_';
/// 語にこの字があれば、記号の名前・ファイル名・利用者の語として見ない（Python の `NAME_FORBIDDEN_CHARS`。PATH_CHARS と "_"）
pub(super) const NAME_FORBIDDEN_CHARS: &str = "/@\\~:_";
const DOT: char = '.';

/// 語の頭の名前と、続きの切れ目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameSplit {
    /// 名前の終わり（続きの並びの始まり。語の中の位置）
    pub end: usize,
    /// 続きを直すときの名前の正しい表記（小文字の打ち方どおりの記号の名前で、表記が違うときだけ）
    pub respelling: Option<String>,
    /// 名前の終わりを表・拡張子・版の形で決められず、推し量ったか（"-" でつないだ名前）。そうなら続きの並びは
    /// `RunKind::MultiCaps`（置き換えに `MULTI_CAPS_MIN_MARGIN` 以上の余裕が要り、頭の大文字を仮名にしない）
    pub guessed: bool,
}

impl NameSplit {
    /// 表・拡張子・版の形で決めた切れ目。
    pub(super) fn known(end: usize, respelling: Option<String>) -> Self {
        Self {
            end,
            respelling,
            guessed: false,
        }
    }
}

/// 語の頭の記号の名前（表の「記号」の節）・ファイル名・版のある名前・"-" でつないだ名前のあとに、ローマ字の続きが
/// くっついていれば切れ目。
///
/// 語に URL・メール・パスの字か "_" があるか、ASCII でない語は `None`。`following_word` は語の後ろの空白1つの向こうの語、
/// `second_word` はそのさらに後ろの語（助詞だけの続きのとき、`following_word` が英語でないローマ字の語か、
/// `second_word` が助詞でなければならない）。
pub fn name_split(
    token: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
    following_word: Option<&str>,
    second_word: Option<&str>,
) -> Result<Option<NameSplit>, ReadingError> {
    let index = SpellingIndex::new(spellings);
    let context = Context {
        token,
        index: &index,
        english_word,
        following_word,
        second_word,
    };
    name_split_with(&context)
}

/// `name_split` の本体（索引を作った後）。
pub(super) fn name_split_with(context: &Context) -> Result<Option<NameSplit>, ReadingError> {
    let token = context.token;
    // chars.rs の字の判定は ASCII でだけ Python の str.lower/isupper と同じなので、この ASCII の門は外さない
    if !token.iter().all(char::is_ascii) || token.iter().any(|&ch| PATH_CHARS.contains(ch) || ch == UNDERSCORE) {
        return Ok(None);
    }
    if let Some(split) = symbol_name_split(context)? {
        return Ok(Some(split));
    }
    if let Some(split) = file_name_split(context)? {
        return Ok(Some(split));
    }
    let names = &bundled_sections().symbol_names;
    let versioned = versioned_name_split(token, names, |tail| name_tail_allowed(context, tail))?;
    if let Some((end, respelling)) = versioned {
        return Ok(Some(NameSplit::known(end, respelling)));
    }
    hyphenated_split(context)
}

/// "-" でつないだ名前（Coca-Cola）のあとの続き。表の記号の名前で始まる語（GPT-4owa、USB-Cde）は見ない（名前の中を、
/// ほかの規則で切らない）。名前は打ったまま。
fn hyphenated_split(context: &Context) -> Result<Option<NameSplit>, ReadingError> {
    if starts_with_symbol_name(context.token) {
        return Ok(None);
    }
    let end = hyphenated_name_split(context.token, |head, tail| hyphen_tail_allowed(context, head, tail))?;
    Ok(end.map(|end| NameSplit {
        end,
        respelling: None,
        guessed: true,
    }))
}

/// "-" でつないだ名前の最後の部分の頭 `head`（Cola・Eleven）のあとの続き `tail` を認めるか（Python の
/// `_hyphen_tail_allowed`）。
///
/// 頭＋続きの頭の助詞が英単語・表の語なら切らない（No-Code の Co＋de）。続きが助詞・文末の語そのものなら、頭が大文字の
/// 並び（D2）か、語の終わりらしい英単語・表の語（Cola・Eleven）でなければならない（Rio-Grande の Gran は切らない）。
/// そのほかは `name_tail_allowed` と同じで、2字の助詞なら頭が読めないこと（Spider-Man の man）も見る。
fn hyphen_tail_allowed(context: &Context, head: &[char], tail: &[char]) -> Result<bool, ReadingError> {
    let lowered = to_string(&lower(head));
    for particle in PARTICLES.iter().filter(|p| starts_with_at(tail, 0, p)) {
        if is_english_word(context, &format!("{lowered}{particle}"))? {
            return Ok(false);
        }
    }
    let final_word = is_particle(tail) || is_sentence_final(tail);
    if final_word && !is_upper_word(head) {
        let ends_a_word = head_ends_a_word(context, head)? && is_english_word(context, &lowered)?;
        if !ends_a_word {
            return Ok(false);
        }
    }
    name_tail_allowed_with(context, tail, head, true)
}

/// 語の頭が記号の名前（大文字・小文字を問わない）。長い名前から試す（gpt-4o を gpt-4 より先に）。
fn symbol_name_split(context: &Context) -> Result<Option<NameSplit>, ReadingError> {
    let token = context.token;
    let lowered = lower(token);
    let mut keys: Vec<(Vec<char>, &str, &str)> = bundled_sections()
        .symbol_names
        .entries()
        .map(|(key, spelling)| (key.chars().collect::<Vec<char>>(), key, spelling))
        .filter(|(key, _, _)| token.len() > key.len() && lowered.starts_with(key))
        .collect();
    keys.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.1.cmp(b.1)));
    for (key, key_text, spelling) in keys {
        if name_tail_allowed(context, &token[key.len()..])? {
            let typed_as_key = token[..key.len()] == key[..] && spelling != key_text;
            return Ok(Some(NameSplit::known(
                key.len(),
                typed_as_key.then(|| spelling.to_string()),
            )));
        }
    }
    Ok(None)
}

/// 語の最後の "." の前がファイル名の字（`is_file_base`）、後ろが拡張子（表のとおり）＋続き。長い拡張子から試す
/// （json を js より先に。続きが認められなければ次の拡張子）。
fn file_name_split(context: &Context) -> Result<Option<NameSplit>, ReadingError> {
    let token = context.token;
    let Some(dot) = token.iter().rposition(|&ch| ch == DOT).filter(|&dot| dot > 0) else {
        return Ok(None);
    };
    if !is_file_base(&token[..dot]) {
        return Ok(None);
    }
    let rest = &token[dot + 1..];
    let mut extensions: Vec<&str> = FILE_EXTENSIONS
        .iter()
        .copied()
        .filter(|ext| rest.len() > ext.len() && starts_with_at(rest, 0, ext))
        .collect();
    extensions.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    for extension in extensions {
        if name_tail_allowed(context, &rest[extension.len()..])? {
            return Ok(Some(NameSplit::known(dot + 1 + extension.len(), None)));
        }
    }
    Ok(None)
}

/// ファイル名の、拡張子の前の部分か（Python の `FILE_BASE`: `\.?[A-Za-z0-9][A-Za-z0-9-]*(?:\.[A-Za-z0-9][A-Za-z0-9-]*)*`）。
fn is_file_base(base: &[char]) -> bool {
    let base = base.strip_prefix(&[DOT]).unwrap_or(base);
    !base.is_empty()
        && base.split(|&ch| ch == DOT).all(|label| {
            label.first().is_some_and(char::is_ascii_alphanumeric)
                && label.iter().all(|&ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
}

/// 語が表の記号の名前（大文字・小文字を問わない）で始まるか（名前そのものも含む）。
pub fn starts_with_symbol_name(token: &[char]) -> bool {
    bundled_symbol_names().starts_any(&lower(token))
}

/// 名前のあとの続きを認めるか。英語の続き（`is_english_tail`）は認めない。そうでなければ、続き全体が文末の語で
/// 語の後ろに空白とローマ字の語がないか、助詞で始まるローマ字（助詞のあとは `MIN_SYMBOL_TAIL_AFTER_PARTICLE` 字以上）。
/// 助詞だけの続きで名前が読めるかは見ない（"-" でつないだ名前だけは `name_tail_allowed_with` で見る）。
pub(super) fn name_tail_allowed(context: &Context, tail: &[char]) -> Result<bool, ReadingError> {
    name_tail_allowed_with(context, tail, &[], false)
}

/// `name_tail_allowed` の、名前の最後の部分の頭 `head` と、2字の助詞だけの続きで頭を見るか（`check_head`）を渡せるもの。
fn name_tail_allowed_with(
    context: &Context,
    tail: &[char],
    head: &[char],
    check_head: bool,
) -> Result<bool, ReadingError> {
    if !is_romaji_token(tail) || is_english_tail(context, tail)? {
        return Ok(false);
    }
    if is_sentence_final(tail) && context.following_word.is_none() {
        return Ok(true);
    }
    let rule = TailRule {
        min_after: MIN_SYMBOL_TAIL_AFTER_PARTICLE,
        check_head,
    };
    tail_allowed(context, head, tail, rule)
}

fn is_sentence_final(chars: &[char]) -> bool {
    SENTENCE_FINAL_TAILS.contains(&to_string(chars).as_str())
}

/// 続き全体か、助詞のあとの部分（`MIN_GLUED_TAIL_CHARS` 字以上）が英語の語か: 表の語（表記を小文字にしたもの）、
/// `ENGLISH_FUNCTION_WORDS`、英単語かを見る関数が英単語とみなす語。助詞・文末の語そのものは見ない。
fn is_english_tail(context: &Context, tail: &[char]) -> Result<bool, ReadingError> {
    let mut parts: Vec<&[char]> = vec![tail];
    for particle in PARTICLES.iter().filter(|p| starts_with_at(tail, 0, p)) {
        parts.push(&tail[particle.chars().count()..]);
    }
    for part in parts {
        if part.len() < MIN_GLUED_TAIL_CHARS || is_particle(part) || is_sentence_final(part) {
            continue;
        }
        if is_english_word(context, &to_string(part))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 英語の語か: 表の語（表記を小文字にしたもの）、`ENGLISH_FUNCTION_WORDS`、英単語かを見る関数が英単語とみなす語。
fn is_english_word(context: &Context, word: &str) -> Result<bool, ReadingError> {
    if context.index.has_lowered(word) || is_function_word(word) {
        return Ok(true);
    }
    context.is_english(word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::to_chars;

    #[test]
    fn empty_and_guarded_tokens_have_no_split() {
        let spellings = Spellings::new();
        assert_eq!(name_split(&[], &spellings, None, None, None).expect("判定"), None);
        assert_eq!(
            name_split(&to_chars("src/index.jswo"), &spellings, None, None, None).expect("判定"),
            None
        );
        let split = name_split(&to_chars("next.jsde"), &spellings, None, Some("tsukutta"), None).expect("判定");
        assert_eq!(split, Some(NameSplit::known(7, Some("Next.js".to_string()))));
        // 文末の語だけの続きは、後ろに語がないときだけ（空の語でもあるとみなす）
        assert!(name_split(&to_chars("next.jsdesu"), &spellings, None, None, None)
            .expect("判定")
            .is_some());
        assert_eq!(
            name_split(&to_chars("next.jsdesu"), &spellings, None, Some(""), None).expect("判定"),
            None
        );
    }

    #[test]
    fn forbidden_chars_are_the_path_chars_and_underscore() {
        assert_eq!(NAME_FORBIDDEN_CHARS, format!("{PATH_CHARS}{UNDERSCORE}"));
    }

    #[test]
    fn english_word_errors_are_passed_on() {
        let failing = |_: &str| -> Result<bool, ReadingError> { Err(ReadingError::new("試験")) };
        let found = name_split(
            &to_chars("next.jsnotation"),
            &Spellings::new(),
            Some(&failing),
            None,
            None,
        );
        assert!(found.is_err());
    }
}
