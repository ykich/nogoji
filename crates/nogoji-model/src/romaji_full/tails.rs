//! ローマ字の続きを認めるかの判断（Python の `romaji_full_tails`。`multi_caps` から分けたもの。2026-11-26）。モデルを使わない。
//!
//! 語の頭の名前（大文字の語・記号の名前・ファイル名・利用者の語）のあとに、くっついた小文字の続きを、ローマ字の続きとして
//! 並びにしてよいか（`tail_allowed`）。使うのは `multi_caps::multi_caps_run` と `name_split`。
//! - 続きは助詞（`PARTICLES`）で始まる小文字のローマ字で、助詞から始まる部分が英単語でない
//! - 助詞のあとが `MIN_TAIL_AFTER_PARTICLE` 字以上で、仮名の単位と表の小文字の表記で覆えるか、語が助詞で終わって空白の
//!   向こうに英語でないローマ字の語が続く（`follows_romaji_word`）か、向こうの語のさらに後ろが助詞
//!   （`followed_by_particle_phrase`。GitHubActionsde CI wo）
//!
//! 語の分け方を試す関数どうしが共有するもの（`Context`）と、表の表記の索引（`SpellingIndex`）もここに置く。

use std::collections::BTreeSet;

use nogoji_core::ReadingError;

use super::chars::{
    is_ascii_alpha_word, is_romaji_token, is_upper_word, lower, starts_with_at, starts_with_particle, to_string,
    PARTICLES,
};
use super::kana::{is_readable, romaji_edges};
use super::runs::{Spellings, MIN_SPELLING_CHARS};
use super::segment::{is_function_word, ExtraWord};

/// 大文字の並び・表の表記とみなす最短の字数
pub(super) const MIN_CAPS_WORD_CHARS: usize = 2;
/// 頭だけ大文字の語にくっついたローマ字の続きを、それだけで認める最短の字数（2字の助詞だけなら頭も見る）
pub(super) const MIN_GLUED_TAIL_CHARS: usize = 3;
/// 続きで、助詞のあとに要る最短の字数（none・node・token を除く）
pub(super) const MIN_TAIL_AFTER_PARTICLE: usize = 4;
/// 語が助詞で終わるとき、後ろのローマ字の語に要る最短の字数（英語の to・a・in を除く）
const MIN_FOLLOWING_WORD_CHARS: usize = 3;
/// 語が助詞で終わり、空白の向こうにどんな語（大文字・英単語・ローマ字）が続いてもよい助詞（2026-11-26）
const SPACED_PARTICLES: [&str; 11] = ["de", "ni", "no", "wo", "ga", "to", "ha", "mo", "kara", "made", "ya"];
/// 上の場合に、空白の向こうの語のさらに後ろに要る助詞（英語の語・略語にもある綴りは入れない）
const FOLLOWING_PARTICLES: [&str; 5] = ["wo", "ni", "ga", "de", "kara"];
/// 上の場合に、頭1字だけ大文字の最後の語の頭に要る最短の字数（Promo の Pro、Gizmo の Giz は語の一部の綴り）
const MIN_PHRASE_HEAD_CHARS: usize = 4;
const VOWELS: &str = "aiueo";
const HYPHEN: char = '-';

/// 表の表記を、大文字で始まるもの（語の頭）と小文字だけのもの（続きの中の deploy）などに分けたもの（Python の
/// `SpellingIndex`）。
pub(super) struct SpellingIndex {
    pub(super) capitalised: BTreeSet<Vec<char>>,
    lowercase: BTreeSet<Vec<char>>,
    pub(super) capitalised_sizes: Vec<usize>,
    lowercase_sizes: Vec<usize>,
    /// 小文字で始まり大文字を含む表記（iPad・macOS。multi_caps_run の最初の語）
    pub(super) lower_start: BTreeSet<Vec<char>>,
    pub(super) lower_start_sizes: Vec<usize>,
    /// 表記を小文字にしたもの（表の打ち方の代わり）
    lowered: BTreeSet<String>,
    /// 大文字の語のあいだの助詞の前の語になる表記（2字以上の、大文字を含む英字だけの表記。Go も使う）
    pub(super) inner_words: BTreeSet<Vec<char>>,
    pub(super) inner_sizes: Vec<usize>,
}

impl SpellingIndex {
    pub(super) fn new(spellings: &Spellings) -> Self {
        let all: Vec<Vec<char>> = spellings.iter().map(|w| w.chars().collect()).collect();
        let long_enough: Vec<&Vec<char>> = all
            .iter()
            .filter(|w| w.len() >= MIN_SPELLING_CHARS && w.iter().all(char::is_ascii))
            .collect();
        let pick = |words: &[&Vec<char>], keep: fn(&[char]) -> bool| -> BTreeSet<Vec<char>> {
            words
                .iter()
                .filter(|w| keep(w.as_slice()))
                .map(|w| w.to_vec())
                .collect()
        };
        let capitalised = pick(&long_enough, |w| w[0].is_ascii_uppercase());
        let lowercase = pick(&long_enough, |w| w.iter().all(char::is_ascii_lowercase));
        let lower_start = pick(&long_enough, |w| w[0].is_ascii_lowercase() && has_upper(w));
        let every: Vec<&Vec<char>> = all.iter().collect();
        let inner_words = pick(&every, |w| {
            w.len() >= MIN_CAPS_WORD_CHARS && is_ascii_alpha_word(w) && has_upper(w)
        });
        Self {
            capitalised_sizes: sizes(&capitalised),
            lowercase_sizes: sizes(&lowercase),
            lower_start_sizes: sizes(&lower_start),
            inner_sizes: sizes(&inner_words),
            capitalised,
            lowercase,
            lower_start,
            inner_words,
            lowered: spellings.iter().map(|w| w.to_lowercase()).collect(),
        }
    }

    /// 表記を小文字にしたものにあるか（後ろの語・続きが表の語か）。
    pub(super) fn has_lowered(&self, word: &str) -> bool {
        self.lowered.contains(word)
    }
}

fn has_upper(word: &[char]) -> bool {
    word.iter().any(char::is_ascii_uppercase)
}

/// 長さの集まり（長い順）。
fn sizes(words: &BTreeSet<Vec<char>>) -> Vec<usize> {
    let set: BTreeSet<usize> = words.iter().map(Vec::len).collect();
    set.into_iter().rev().collect()
}

/// 1回の呼び出しで、語の分け方を試す関数どうしが共有するもの（Python の `TailContext`）。
pub(super) struct Context<'a> {
    pub(super) token: &'a [char],
    pub(super) index: &'a SpellingIndex,
    pub(super) english_word: ExtraWord<'a>,
    /// 語の後ろの、空白1つの向こうの語
    pub(super) following_word: Option<&'a str>,
    /// `following_word` のさらに後ろの、空白1つの向こうの語（2026-11-26）
    pub(super) second_word: Option<&'a str>,
}

impl Context<'_> {
    /// 英単語かを見る関数があり、それが英単語とみなすか。
    pub(super) fn is_english(&self, word: &str) -> Result<bool, ReadingError> {
        match self.english_word {
            Some(english) => english(word),
            None => Ok(false),
        }
    }
}

/// 続きの条件の違い（Python の `tail_allowed` の min_after と check_head）。
#[derive(Debug, Clone, Copy)]
pub(super) struct TailRule {
    /// 助詞のあとの最短の字数
    pub(super) min_after: usize,
    /// 2字の助詞だけの続きで、頭がローマ字として読めないか・語の終わりらしいかを見るか
    pub(super) check_head: bool,
}

impl TailRule {
    pub(super) const MULTI_CAPS: Self = Self {
        min_after: MIN_TAIL_AFTER_PARTICLE,
        check_head: true,
    };
}

pub(super) fn starts_with_particle_word(chars: &[char]) -> bool {
    starts_with_particle(chars, 0)
}

/// 助詞そのものか。
pub(super) fn is_particle(chars: &[char]) -> bool {
    PARTICLES.iter().any(|p| p.chars().eq(chars.iter().copied()))
}

/// 最後の語 `head` のあとの続き `tail` を認めるか（Python の `tail_allowed`）。
///
/// 小文字のローマ字の字だけで助詞で始まり、英単語かを見る関数が続き全体（`MIN_GLUED_TAIL_CHARS` 字以上で、助詞
/// そのものでない）を英単語とみなさず、助詞のどれかで分けたときに `after_particle_allowed` が認めるとき。
pub(super) fn tail_allowed(
    context: &Context,
    head: &[char],
    tail: &[char],
    rule: TailRule,
) -> Result<bool, ReadingError> {
    if !is_romaji_token(tail) || !starts_with_particle_word(tail) {
        return Ok(false);
    }
    let whole_word = tail.len() >= MIN_GLUED_TAIL_CHARS && !is_particle(tail);
    if whole_word && context.is_english(&to_string(tail))? {
        return Ok(false);
    }
    for particle in PARTICLES.iter().filter(|p| starts_with_at(tail, 0, p)) {
        if after_particle_allowed(context, head, tail, particle, rule)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 続きを、助詞 `particle` とそのあと（after）に分けたときに認めるか（Python の `after_particle_allowed`）。
///
/// after が空なら、助詞が2字のとき頭が読めないこと（`check_head` が偽か、頭が大文字の並び GO・CI なら見ない）と、
/// 後ろに英語でないローマ字の語が続くか、助詞が `SPACED_PARTICLES` で後ろの語のさらに後ろが助詞（後者で `check_head`
/// なら、頭が語の終わりらしいこと: `head_ends_a_word`）。そうでなければ after が `min_after` 字以上で、"-" で始まらず、
/// 仮名の単位と表の小文字の表記で覆えること。
fn after_particle_allowed(
    context: &Context,
    head: &[char],
    tail: &[char],
    particle: &str,
    rule: TailRule,
) -> Result<bool, ReadingError> {
    let after = &tail[particle.chars().count()..];
    if !after.is_empty() {
        return Ok(after.len() >= rule.min_after && after[0] != HYPHEN && covered(after, context.index));
    }
    let head_ok =
        !rule.check_head || tail.len() >= MIN_GLUED_TAIL_CHARS || is_upper_word(head) || !is_readable(&lower(head));
    if !head_ok {
        return Ok(false);
    }
    if follows_romaji_word(context)? {
        return Ok(true);
    }
    if !SPACED_PARTICLES.contains(&particle) || !followed_by_particle_phrase(context) {
        return Ok(false);
    }
    Ok(!rule.check_head || head_ends_a_word(context, head)?)
}

/// 頭（助詞の前）が語の終わりらしいか: 大文字の並び（GO・D2）か、`MIN_PHRASE_HEAD_CHARS` 字以上で子音で終わるか
/// 英単語。Actions・Maps・Studio は真、Pro・Giz・Lot・Volca・Incogni は偽。
pub(super) fn head_ends_a_word(context: &Context, head: &[char]) -> Result<bool, ReadingError> {
    if is_upper_word(head) {
        return Ok(true);
    }
    let Some(last) = head.last().filter(|_| head.len() >= MIN_PHRASE_HEAD_CHARS) else {
        return Ok(false);
    };
    let ends_with_vowel = last.to_lowercase().all(|ch| VOWELS.contains(ch));
    Ok(!ends_with_vowel || context.is_english(&to_string(&lower(head)))?)
}

/// 全体を、ローマ字の単位と表の小文字の表記（`MIN_SPELLING_CHARS` 字以上）で覆えるか。空なら偽。
fn covered(text: &[char], index: &SpellingIndex) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut reachable = vec![false; text.len() + 1];
    reachable[0] = true;
    for start in 0..text.len() {
        if !reachable[start] {
            continue;
        }
        for (end, _) in romaji_edges(text, start) {
            if let Some(slot) = reachable.get_mut(end) {
                *slot = true;
            }
        }
        for &size in &index.lowercase_sizes {
            if start + size <= text.len() && index.lowercase.contains(&text[start..start + size]) {
                reachable[start + size] = true;
            }
        }
    }
    reachable[text.len()]
}

/// 語の後ろの語が、英語でないローマ字の語か（Python の `follows_romaji_word`）: 小文字のローマ字の字だけで
/// `MIN_FOLLOWING_WORD_CHARS` 字以上、ローマ字として読める、表の語・`ENGLISH_FUNCTION_WORDS` でない、英単語かを見る
/// 関数が英単語とみなさない。
fn follows_romaji_word(context: &Context) -> Result<bool, ReadingError> {
    let Some(word) = context.following_word else {
        return Ok(false);
    };
    let chars: Vec<char> = word.chars().collect();
    if chars.len() < MIN_FOLLOWING_WORD_CHARS || !is_romaji_token(&chars) {
        return Ok(false);
    }
    if context.index.has_lowered(word) || is_function_word(word) || !is_readable(&chars) {
        return Ok(false);
    }
    Ok(!context.is_english(word)?)
}

/// 語の後ろの語（大文字・英単語・数字・記号の名前でもよい）のさらに後ろが、`FOLLOWING_PARTICLES` の助詞か
/// （Python の `followed_by_particle_phrase`。CI wo、props wo）。後ろの語そのものが助詞か英語の機能語なら偽。
/// 後ろの語は小文字にして見るが、さらに後ろの語はそのまま見る。
fn followed_by_particle_phrase(context: &Context) -> bool {
    let (Some(word), Some(second)) = (context.following_word, context.second_word) else {
        return false;
    };
    let lowered: Vec<char> = lower(&word.chars().collect::<Vec<char>>());
    if is_particle(&lowered) || is_function_word(&to_string(&lowered)) {
        return false;
    }
    FOLLOWING_PARTICLES.contains(&second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::to_chars;

    fn context<'a>(index: &'a SpellingIndex, following: Option<&'a str>, second: Option<&'a str>) -> Context<'a> {
        Context {
            token: &[],
            index,
            english_word: None,
            following_word: following,
            second_word: second,
        }
    }

    #[test]
    fn heads_that_end_a_word() {
        let index = SpellingIndex::new(&Spellings::new());
        let context = context(&index, None, None);
        for (head, expected) in [
            ("Actions", true),
            ("D2", true),
            ("Pro", false),
            ("Volca", false),
            ("Maps", true),
        ] {
            assert_eq!(
                head_ends_a_word(&context, &to_chars(head)).expect("判定"),
                expected,
                "{head}"
            );
        }
    }

    #[test]
    fn particle_phrases_need_a_particle_after_the_next_word() {
        let index = SpellingIndex::new(&Spellings::new());
        assert!(followed_by_particle_phrase(&context(&index, Some("CI"), Some("wo"))));
        // 後ろの語そのものが助詞、さらに後ろが英語にもある綴り（to）、さらに後ろは小文字にしない
        assert!(!followed_by_particle_phrase(&context(&index, Some("WO"), Some("wo"))));
        assert!(!followed_by_particle_phrase(&context(&index, Some("CI"), Some("to"))));
        assert!(!followed_by_particle_phrase(&context(&index, Some("CI"), Some("WO"))));
        assert!(!followed_by_particle_phrase(&context(&index, Some("CI"), None)));
    }

    #[test]
    fn inner_words_include_two_letter_spellings() {
        let spellings: Spellings = ["Go", "ChatGPT", "iPad", "github", "Next.js"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let index = SpellingIndex::new(&spellings);
        assert!(index.inner_words.contains(&to_chars("Go")) && index.inner_words.contains(&to_chars("iPad")));
        assert!(!index.inner_words.contains(&to_chars("github")) && !index.inner_words.contains(&to_chars("Next.js")));
        assert_eq!(index.lower_start_sizes, [4]);
        assert_eq!(index.inner_sizes, [7, 4, 2]);
    }
}
