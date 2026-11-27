//! 英字だった部分を書く文字種（片仮名の規則）。Python の `romaji_candidates.latin_scripts` と同じ（コミット b9f04f8）。
//!
//! - 前か後ろが片仮名で、もう一方が片仮名・記号・文の端: 片仮名だけ（パソkン、「mール」）
//! - 片仮名と、平仮名か漢字にはさまれている: 平仮名と片仮名の両方を同じ費用で作り、言語モデルに選ばせる
//! - 片仮名に接していない: 平仮名だけ（漢字への変換は、隣の漢字語を読みに戻した候補が担う）
//!
//! 長音記号 ー は、直前なら ー の前の文字（そーk は平仮名、コーk は片仮名）、直後なら ー を飛ばした先の文字（mール はル）で決める。

use nogoji_core::{has_kanji, Span};
use serde::Serialize;

use super::spans::is_katakana;
use crate::zenz_text::is_hiragana;

const LONG_VOWEL_MARK: char = 'ー';

/// 英字だった部分を書く文字種。並びは作る順（平仮名が先）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    Hiragana,
    Katakana,
}

impl Script {
    /// Python と同じ名前。
    pub fn as_str(self) -> &'static str {
        match self {
            Script::Hiragana => "hiragana",
            Script::Katakana => "katakana",
        }
    }
}

/// 隣の文字の種類（判定の途中だけで使う）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hiragana,
    Katakana,
    Kanji,
}

/// chars[index] の文字種。平仮名・片仮名・漢字のどれでもなければ `None`。ー は直前の文字の文字種に従う。
fn kind_at(chars: &[char], index: usize) -> Option<Kind> {
    let &ch = chars.get(index)?;
    if ch == LONG_VOWEL_MARK {
        return index.checked_sub(1).and_then(|before| kind_at(chars, before));
    }
    if is_hiragana(ch) {
        return Some(Kind::Hiragana);
    }
    if is_katakana(ch) {
        return Some(Kind::Katakana);
    }
    has_kanji(&ch.to_string()).then_some(Kind::Kanji)
}

/// 英字の直後 chars[index] の文字種。ー の直前は英字自身なので、ー を飛ばした先の文字で決める（mール → ル）。
fn kind_after(chars: &[char], mut index: usize) -> Option<Kind> {
    while chars.get(index) == Some(&LONG_VOWEL_MARK) {
        index += 1;
    }
    kind_at(chars, index)
}

/// 英字の並び span の部分を書く文字種。
pub fn latin_scripts(chars: &[char], span: Span) -> Vec<Script> {
    let before = span.start.checked_sub(1).and_then(|index| kind_at(chars, index));
    let after = kind_after(chars, span.end);
    let sides = [before, after];
    if !sides.contains(&Some(Kind::Katakana)) {
        return vec![Script::Hiragana];
    }
    if sides.contains(&Some(Kind::Hiragana)) || sides.contains(&Some(Kind::Kanji)) {
        return vec![Script::Hiragana, Script::Katakana];
    }
    vec![Script::Katakana]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts(text: &str, start: usize, end: usize) -> Vec<Script> {
        let chars: Vec<char> = text.chars().collect();
        latin_scripts(&chars, Span::new(start, end))
    }

    #[test]
    fn the_script_of_the_latin_part_follows_its_neighbours() {
        use Script::{Hiragana as H, Katakana as K};
        assert_eq!(scripts("パソkンを買う。", 2, 3), vec![K]);
        assert_eq!(scripts("mールを送る。", 0, 1), vec![K]);
        assert_eq!(scripts("会議室mールで。", 3, 4), vec![H, K]);
        assert_eq!(scripts("「mール」を見て。", 1, 2), vec![K]);
        assert_eq!(scripts("今日はさmくて。", 4, 5), vec![H]);
        assert_eq!(scripts("そーkで。", 2, 3), vec![H]);
        assert_eq!(scripts("コーkで。", 2, 3), vec![H, K]);
        assert_eq!(scripts("ーkの", 1, 2), vec![H]);
        assert_eq!(scripts("これはアプr", 5, 6), vec![K]);
        assert_eq!(scripts("はmー。", 1, 2), vec![H]);
    }
}
