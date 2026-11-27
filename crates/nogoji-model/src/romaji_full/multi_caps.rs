//! 大文字の語が2つ以上くっつき、後ろにローマ字の続きがある語（NextAuthwotsukau、GitHubActionsdedeploy）の、
//! 最後の大文字の語の始まり（Python の `romaji_full_runs.multi_caps_run`。2026-11-25）。
//!
//! 続きの条件（`tails::tail_allowed`）は、記号の名前・ファイル名のあとの続き（`name_split`）と共有する。語の頭は、
//! 小文字で始まる表の表記（iPad・macOS）でもよい（iPadAirde。2026-11-26）。

use std::collections::HashMap;

use nogoji_core::ReadingError;

use super::chars::{is_capitalised_token, lower, to_string};
use super::runs::{Spellings, MIN_SPELLING_CHARS};
use super::segment::ExtraWord;
use super::tails::{
    is_particle, starts_with_particle_word, tail_allowed, Context, SpellingIndex, TailRule, MIN_CAPS_WORD_CHARS,
    MIN_GLUED_TAIL_CHARS,
};

/// 大文字の語が2つ以上くっついた語を見る、語の最長の字数
pub const MAX_MULTI_CAPS_CHARS: usize = 64;
const MIN_MULTI_CAPS_WORDS: usize = 2;
const APOSTROPHE: char = '\'';

/// 大文字の語が2つ以上くっつき、後ろにローマ字の続きがある語の、最後の大文字の語の始まり。当てはまらなければ `None`。
///
/// GitHubActionsdedeploy → 6、NextAuthwotsukau → 4、NextAPIwotsukau → 4、iPadAirde → 4。`MAX_MULTI_CAPS_CHARS` 字より
/// 長い語、頭が大文字でも小文字で始まる表の表記でもない語、ASCII でない語、"'" を含む語は `None`。`following_word` は
/// 語の後ろの空白1つの向こうの語、`second_word` はそのさらに後ろの語。
pub fn multi_caps_run(
    token: &[char],
    spellings: &Spellings,
    english_word: ExtraWord,
    following_word: Option<&str>,
    second_word: Option<&str>,
) -> Result<Option<usize>, ReadingError> {
    let index = SpellingIndex::new(spellings);
    let context = Context {
        token,
        index: &index,
        english_word,
        following_word,
        second_word,
    };
    multi_caps_run_with(&context)
}

/// `multi_caps_run` の本体（索引を作った後）。
pub(super) fn multi_caps_run_with(context: &Context) -> Result<Option<usize>, ReadingError> {
    let token = context.token;
    // chars.rs の字の判定は ASCII でだけ Python の str.lower/isupper と同じなので、この ASCII の門は外さない
    let simple = token.len() <= MAX_MULTI_CAPS_CHARS && token.iter().all(char::is_ascii);
    if !simple || token.contains(&APOSTROPHE) {
        return Ok(None);
    }
    let upper_start = token.first().is_some_and(char::is_ascii_uppercase);
    if !upper_start && lower_start_ends(token, context.index).is_empty() {
        return Ok(None);
    }
    let mut search = Search {
        context,
        memo: HashMap::new(),
    };
    search.last_word_start(0, 0)
}

/// 位置ごとの答えを覚えて、語の分け方を試す（再帰の深さは語の字数まで）。
struct Search<'c, 'a> {
    context: &'c Context<'a>,
    /// (位置, 前の大文字の語の数。MIN_MULTI_CAPS_WORDS - 1 で頭打ち) → 最後の語の始まり
    memo: HashMap<(usize, usize), Option<usize>>,
}

impl Search<'_, '_> {
    fn last_word_start(&mut self, position: usize, before: usize) -> Result<Option<usize>, ReadingError> {
        let key = (position, before.min(MIN_MULTI_CAPS_WORDS - 1));
        if let Some(&found) = self.memo.get(&key) {
            return Ok(found);
        }
        let found = self.try_last_word(key.0, key.1)?;
        self.memo.insert(key, found);
        Ok(found)
    }

    /// `position` の大文字の語を最後の語とするか、次の大文字の語へ進むかを試す（Python の `_last_word_start`）。
    fn try_last_word(&mut self, position: usize, before: usize) -> Result<Option<usize>, ReadingError> {
        let context = self.context;
        let token = context.token;
        let enough = before + 1 >= MIN_MULTI_CAPS_WORDS;
        if enough && glued_last_word(context, &token[position..])? {
            return Ok(Some(position)); // 最後の語が続きとくっついている。英語の終わりは segment が決める
        }
        for end in word_ends(token, position, context.index) {
            if end >= token.len() {
                continue;
            }
            if token[end].is_ascii_uppercase() {
                if let Some(found) = self.last_word_start(end, before + 1)? {
                    return Ok(Some(found));
                }
            } else if enough {
                // 最後の語が表の表記か大文字の並び（APIwotsukau）。表の表記なら語の終わりは決まっているので、2字の助詞
                // でも頭が読めるか（WiFi＋ni）は見ない（2026-11-26）
                let head = &token[position..end];
                let rule = TailRule {
                    check_head: !context.index.capitalised.contains(head),
                    ..TailRule::MULTI_CAPS
                };
                if tail_allowed(context, head, &token[end..], rule)? {
                    return Ok(Some(position));
                }
            }
        }
        Ok(None)
    }
}

/// `position` から始まる大文字の語の終わりの候補。表の表記（長い順）、大文字の並び（全部と、後ろが小文字なら
/// 最後の1字を除いたもの）、[A-Z][a-z]+（後ろが大文字のときだけ）。同じ終わりは1つ（出てきた順）。
/// 語の頭（位置 0）が小文字なら、小文字で始まる表の表記（iPad）だけ。
fn word_ends(token: &[char], position: usize, index: &SpellingIndex) -> Vec<usize> {
    if position == 0 && token.first().is_some_and(char::is_ascii_lowercase) {
        return lower_start_ends(token, index);
    }
    if !token.get(position).is_some_and(char::is_ascii_uppercase) {
        return Vec::new();
    }
    let mut ends: Vec<usize> = index
        .capitalised_sizes
        .iter()
        .map(|size| position + size)
        .filter(|&end| end <= token.len() && index.capitalised.contains(&token[position..end]))
        .collect();
    let caps_end = position
        + token[position..]
            .iter()
            .take_while(|ch| ch.is_ascii_uppercase())
            .count();
    if caps_end - position >= MIN_CAPS_WORD_CHARS {
        ends.push(caps_end);
        let lower_next = token.get(caps_end).is_some_and(char::is_ascii_lowercase);
        if lower_next && caps_end - 1 - position >= MIN_CAPS_WORD_CHARS {
            ends.push(caps_end - 1);
        }
    }
    if caps_end == position + 1 {
        let word_end = caps_end
            + token[caps_end..]
                .iter()
                .take_while(|ch| ch.is_ascii_lowercase())
                .count();
        if word_end > caps_end && token.get(word_end).is_some_and(char::is_ascii_uppercase) {
            ends.push(word_end);
        }
    }
    let mut unique = Vec::with_capacity(ends.len());
    for end in ends {
        if !unique.contains(&end) {
            unique.push(end);
        }
    }
    unique
}

/// 語の頭の、小文字で始まる表の表記（iPad・macOS）の終わり。長い順。
pub(super) fn lower_start_ends(token: &[char], index: &SpellingIndex) -> Vec<usize> {
    index
        .lower_start_sizes
        .iter()
        .copied()
        .filter(|&size| size <= token.len() && index.lower_start.contains(&token[..size]))
        .collect()
}

/// [A-Z][a-z]+ の最後の語に、続きがくっついているか（Authwotsukau）。英単語かを見る関数が、語全体（小文字にして）を
/// 英単語とみなせば偽（Artisan、Photo）。
fn glued_last_word(context: &Context, word: &[char]) -> Result<bool, ReadingError> {
    if !is_capitalised_token(word) || context.is_english(&to_string(&lower(word)))? {
        return Ok(false);
    }
    for split in MIN_SPELLING_CHARS..word.len().saturating_sub(1) {
        let head = &word[..split];
        if !head.iter().all(char::is_ascii_alphabetic) || cuts_english_suffix(context, word, split)? {
            continue;
        }
        if tail_allowed(context, head, &word[split..], TailRule::MULTI_CAPS)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `split` より前の助詞から始まる部分（`MIN_GLUED_TAIL_CHARS` 字以上で、助詞そのものでない）を、英単語かを見る関数が
/// 英単語とみなすか（TodoListmode を de で切ると、mo から始まる mode を切ってしまう）。
fn cuts_english_suffix(context: &Context, word: &[char], split: usize) -> Result<bool, ReadingError> {
    if context.english_word.is_none() {
        return Ok(false);
    }
    for position in 1..split {
        let rest = &word[position..];
        let candidate = starts_with_particle_word(rest) && rest.len() >= MIN_GLUED_TAIL_CHARS && !is_particle(rest);
        if candidate && context.is_english(&to_string(rest))? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::to_chars;

    fn failing(_: &str) -> Result<bool, ReadingError> {
        Err(ReadingError::new("試験"))
    }

    #[test]
    fn long_tokens_stop_at_the_cap() {
        let spellings = Spellings::new();
        let tail = "Authwotsukau";
        let fits = format!("{}{tail}", "Next".repeat((MAX_MULTI_CAPS_CHARS - tail.len()) / 4));
        assert_eq!(fits.len(), MAX_MULTI_CAPS_CHARS);
        assert!(multi_caps_run(&to_chars(&fits), &spellings, None, None, None)
            .expect("判定")
            .is_some());
        let longer = format!("X{fits}");
        assert_eq!(
            multi_caps_run(&to_chars(&longer), &spellings, None, None, None).expect("判定"),
            None
        );
        assert_eq!(multi_caps_run(&[], &spellings, None, None, None).expect("判定"), None);
    }

    #[test]
    fn english_word_errors_are_passed_on() {
        let extra: ExtraWord = Some(&failing);
        let found = multi_caps_run(&to_chars("NextAuthwotsukau"), &Spellings::new(), extra, None, None);
        assert!(found.is_err());
    }

    #[test]
    fn an_empty_following_word_is_not_a_romaji_word() {
        // "SpringBootto ..." の後ろの語は "."だけで、空の語になる（None ではない。Python の _following_word と同じ）
        let spellings = Spellings::new();
        let token = to_chars("SpringBootto");
        assert_eq!(
            multi_caps_run(&token, &spellings, None, Some(""), None).expect("判定"),
            None
        );
        assert_eq!(
            multi_caps_run(&token, &spellings, None, Some("renkei"), None).expect("判定"),
            Some(6)
        );
    }
}
