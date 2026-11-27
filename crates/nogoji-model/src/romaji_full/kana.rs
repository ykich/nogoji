//! 長いローマ字の並び（IME をオフのまま打った文）を、決まった規則で平仮名にする。Python の `romaji_full_kana` と同じ。
//!
//! romaji 段階の `ime_convert` は、表にない並びを英字のまま残す貪欲な変換。こちらは「全部を仮名として読めるか」を
//! 確かめ、読み方が複数あれば（konnichiha の nn）すべて挙げる。
//!
//! 規則:
//! - IME の表（`romaji::kana::ime_table`）の並び
//! - n は、後ろが母音・y でない（子音・文の終わり・'）とき「ん」。n' は「ん」
//! - nn は「ん」。後ろが母音・y のときは「ん＋な行」とも読めるので、両方を挙げる（nn を「ん」とするほうを後ろに）
//! - l・x で打つ小さい母音（la・xa → ぁ）は読まない（英語の llama・lab を壊さないため）。xtu・ltu・xya は読む
//! - 同じ子音（n・l・x 以外）が2つ続いたら、1つ目は「っ」。t の後ろに ch が続いても「っ」（matcha）

use std::sync::OnceLock;

use crate::romaji::kana::{ime_table, VOWELS};
use crate::romaji::ordered::OrderedMap;

const APOSTROPHE: char = '\'';
const HATSUON: &str = "ん";
const SOKUON: &str = "っ";
/// n を1つで「ん」にできない後ろの字（この前の n は「な行」の頭）
const N_NEEDS_PAIR: &str = "aiueoy";
/// 読み方の数の上限（konnichiha のような曖昧さが重なっても増えすぎないように）
pub const MAX_READINGS: usize = 4;
/// 母音・y の前の nn を「ん」と読む方の費用（「ん＋な行」を先に挙げる）
pub const COST_NN_BEFORE_VOWEL: u32 = 1;
/// 小さい仮名を打つ頭のキー（xtu・ltu は読む。重ねても「っ」にしない）と、読まない小さい母音
const SMALL_KANA_KEYS: &str = "lx";
const RARE_SMALL_KANA: &str = "ぁぃぅぇぉゎ";

/// (終わりの位置, 仮名)
pub type Edge = (usize, String);

fn max_ime_keys() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| ime_table().keys().map(|k| k.chars().count()).max().unwrap_or(0))
}

/// `text[start..]` の先頭を、1単位だけ仮名にする方法。
pub fn romaji_edges(text: &[char], start: usize) -> Vec<Edge> {
    let table = ime_table();
    let longest = max_ime_keys().min(text.len().saturating_sub(start));
    let mut edges: Vec<Edge> = (1..=longest)
        .filter_map(|size| {
            let keys: String = text[start..start + size].iter().collect();
            let kana = table.get(&keys)?;
            (!is_rare_small_kana(&keys, kana)).then(|| (start + size, kana.clone()))
        })
        .collect();
    edges.extend(hatsuon_edges(text, start));
    if is_sokuon(text, start) {
        edges.push((start + 1, SOKUON.to_string()));
    }
    edges
}

fn is_rare_small_kana(keys: &str, kana: &str) -> bool {
    keys.starts_with(|ch| SMALL_KANA_KEYS.contains(ch)) && RARE_SMALL_KANA.contains(kana)
}

fn hatsuon_edges(text: &[char], start: usize) -> Vec<Edge> {
    if text.get(start) != Some(&'n') {
        return Vec::new();
    }
    let hatsuon = |end: usize| vec![(end, HATSUON.to_string())];
    match text.get(start + 1) {
        Some(&APOSTROPHE) => hatsuon(start + 2),
        // 「ん＋な行」（konnichi）のときだけ。nnn を「んんん」にしない
        Some('n') => match text.get(start + 2) {
            Some(&ch) if N_NEEDS_PAIR.contains(ch) => hatsuon(start + 1),
            _ => Vec::new(),
        },
        Some(&ch) if N_NEEDS_PAIR.contains(ch) => Vec::new(),
        _ => hatsuon(start + 1),
    }
}

fn is_sokuon(text: &[char], start: usize) -> bool {
    let key = text[start];
    // Python の str.isalpha（並びは ASCII だが、アクセント付きの英字も英字として扱う）
    if !key.is_alphabetic() || VOWELS.contains(key) || key == 'n' || SMALL_KANA_KEYS.contains(key) {
        return false;
    }
    let next = text.get(start + 1).copied();
    next == Some(key) || (key == 't' && next == Some('c') && text.get(start + 2) == Some(&'h'))
}

fn edge_cost(text: &[char], start: usize, end: usize) -> u32 {
    let is_nn = end - start == 2 && text[start] == 'n' && text[start + 1] == 'n';
    let before_pair = text.get(end).is_some_and(|&ch| N_NEEDS_PAIR.contains(ch));
    if is_nn && before_pair {
        COST_NN_BEFORE_VOWEL
    } else {
        0
    }
}

/// `text` 全体を仮名として読む方法（費用の小さい順、最大 `MAX_READINGS` 件）。読めなければ空。
///
/// 後ろから順に表を埋める（再帰しない。長い並びでも深さの上限に当たらない）。
pub fn romaji_readings(text: &[char]) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut suffix: Vec<Vec<(u32, String)>> = vec![Vec::new(); text.len()];
    suffix.push(vec![(0, String::new())]);
    for start in (0..text.len()).rev() {
        let mut found: OrderedMap<String, u32> = OrderedMap::new();
        for (end, kana) in romaji_edges(text, start) {
            let cost = edge_cost(text, start, end);
            for (rest_cost, rest) in &suffix[end] {
                let total = cost + rest_cost;
                let key = format!("{kana}{rest}");
                let best = found.get(&key).map_or(total, |&current| current.min(total));
                found.insert(key, best);
            }
        }
        let mut entries = found.into_entries();
        entries.sort_by_key(|(_, cost)| *cost);
        suffix[start] = entries
            .into_iter()
            .take(MAX_READINGS)
            .map(|(kana, cost)| (cost, kana))
            .collect();
    }
    suffix.swap_remove(0).into_iter().map(|(_, kana)| kana).collect()
}

/// `text` をローマ字としてすべて読めるか。
pub fn is_readable(text: &[char]) -> bool {
    !romaji_readings(text).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(text: &str) -> Vec<String> {
        romaji_readings(&text.chars().collect::<Vec<_>>())
    }

    #[test]
    fn double_n_before_a_vowel_gives_both_readings() {
        assert_eq!(readings("konnichiha"), ["こんにちは", "こんいちは"]);
        assert_eq!(readings("matcha"), ["まっちゃ"]);
        assert!(readings("llama").is_empty());
    }
}
