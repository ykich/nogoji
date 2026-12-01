//! 打ち間違い1つを逆にたどった候補（Python の試作 `gen.py` の `spellings` / `candidates`）。
//!
//! 打った仮名（平仮名）を、ありうるキー列（打ち方）に戻し、キーの打ち間違い1つ（隣のキー・入れ替え・抜け・余分）を
//! 逆に当てて仮名に戻す。仮名の側の打ち間違い（ッ・ー の打ち忘れ、濁点・小さい字の違い）も逆に当てる。
//!
//! 並び順について: Python の試作は、集合（`frozenset` / `set`）を回す所で、並び順が起動ごとのハッシュで変わる
//! （隣のキー、同じ長さの別の打ち方（`hu` と `fu` など）、濁点の組）。ここでは順を固定する:
//! 隣のキーは文字の順、別の打ち方は長さ → 文字の順、濁点の組は `VOICING_PAIRS` の順（逆向きの組はその後）。
//! dev の問い合わせ 193 個では、ハッシュを 20 通り変えても候補の集合（候補ごとの起き方も）は変わらず、変わるのは順だけ。

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;

use super::ime::{ime_convert, ime_table, to_keys};
use crate::romaji::keyboard::adjacent_keys;

/// 打ち間違いの起き方（Python の試作と同じ名前）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    AdjacentKey,
    TransposedKeys,
    DroppedKey,
    ExtraKey,
    MissingSokuonLongMark,
    VoicingSmallKana,
}

impl Cause {
    /// Python と同じ名前。
    pub fn as_str(self) -> &'static str {
        match self {
            Cause::AdjacentKey => "adjacent-key",
            Cause::TransposedKeys => "transposed-keys",
            Cause::DroppedKey => "dropped-key",
            Cause::ExtraKey => "extra-key",
            Cause::MissingSokuonLongMark => "missing-sokuon-long-mark",
            Cause::VoicingSmallKana => "voicing-small-kana",
        }
    }
}

/// 抜けたキーとして足すキー（q・x・l・c は足さない）
const LETTERS: &str = "abcdefghijkmnoprstuvwyz";
/// 隣のキーとして使わないキー（Python の `RARE_KEYS`）
const RARE_KEYS: &str = "qxlc";
/// 打ち方の数の上限（Python の `MAX_SPELLINGS`）
const MAX_SPELLINGS: usize = 8;
/// 打ち方を組み立てる途中で残す数の上限（Python の `8 * MAX_SPELLINGS`）
const MAX_PARTIAL_SPELLINGS: usize = 8 * MAX_SPELLINGS;
/// 「っ」の印（次のキーを重ねて打つ）
const SOKUON_MARK: &str = "@S";
/// 「っ」を次のキーの重ね打ちにできない、次のキー
const NOT_DOUBLED: &str = "aiueon-";
/// 濁点・半濁点・小さい字で入れ替わる仮名の組（Python の `VOICING_PAIRS`）
const VOICING_PAIRS: &str = "かが きぎ くぐ けげ こご さざ しじ すず せぜ そぞ ただ ちぢ つづ てで とど \
はば ひび ふぶ へべ ほぼ はぱ ひぴ ふぷ へぺ ほぽ ばぱ びぴ ぶぷ べぺ ぼぽ うゔ \
あぁ いぃ うぅ えぇ おぉ やゃ ゆゅ よょ つっ わゎ";
/// 大きい字 → 小さい字にする組と、その前に来てよい字（tei → ティ など。Python の `_SMALL` / `_SMALL_AFTER`）
const SMALL_AFTER: [(char, char, &str); 4] = [
    ('い', 'ぃ', "てでう"),
    ('え', 'ぇ', "ちしじうてで"),
    ('お', 'ぉ', "う"),
    ('あ', 'ぁ', "ふう"),
];

/// 仮名（1〜2字）→ 別の打ち方（Python の `_ALT`。x・l・q・c で始まるもの、4キー以上、`-` は除く）。
/// 打ち方は長さ → 文字の順に並べる。
fn alternatives() -> &'static HashMap<String, Vec<String>> {
    static TABLE: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: HashMap<String, Vec<String>> = HashMap::new();
        for (keys, kana) in &ime_table().entries {
            let first = keys.chars().next().unwrap_or(' ');
            if "xlqc".contains(first) || keys.chars().count() > 3 || keys == "-" {
                continue;
            }
            table.entry(kana.clone()).or_default().push(keys.clone());
        }
        for options in table.values_mut() {
            options.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
            options.dedup();
        }
        table
    })
}

/// 平仮名 `hira` を打つキー列（Python の `spellings`）。`to_keys` の打ち方が先頭、ほかに別の打ち方。
pub(crate) fn spellings(hira: &str) -> Vec<String> {
    let Some(canonical) = to_keys(hira) else {
        return Vec::new();
    };
    let Some(units) = spelling_units(hira) else {
        return vec![canonical];
    };
    let mut results = vec![String::new()];
    for unit in units.iter().rev() {
        let mut next = Vec::new();
        for option in unit {
            for tail in &results {
                if option == SOKUON_MARK {
                    if let Some(key) = tail.chars().next().filter(|key| !NOT_DOUBLED.contains(*key)) {
                        next.push(format!("{key}{tail}"));
                    }
                } else {
                    next.push(format!("{option}{tail}"));
                }
            }
        }
        next.truncate(MAX_PARTIAL_SPELLINGS);
        results = next;
    }
    let mut valid = vec![canonical.clone()];
    for keys in results {
        if keys != canonical && !valid.contains(&keys) && ime_convert(&keys) == hira {
            valid.push(keys);
        }
    }
    valid.truncate(MAX_SPELLINGS);
    valid
}

/// 打ち方の単位ごとの選択肢。表にも「っ」「ん」「ー」にも当たらない字があれば `None`（`to_keys` の打ち方だけにする）。
fn spelling_units(hira: &str) -> Option<Vec<Vec<String>>> {
    let alternatives = alternatives();
    let chars: Vec<char> = hira.chars().collect();
    let mut units = Vec::new();
    let mut position = 0;
    'outer: while position < chars.len() {
        for size in [2, 1] {
            if position + size > chars.len() {
                continue;
            }
            let unit: String = chars[position..position + size].iter().collect();
            if let Some(options) = alternatives.get(&unit) {
                units.push(options.clone());
                position += size;
                continue 'outer;
            }
        }
        let options = match chars[position] {
            'っ' => vec![SOKUON_MARK.to_string()],
            'ん' => vec!["n".to_string(), "nn".to_string()],
            'ー' => vec!["-".to_string()],
            _ => return None,
        };
        units.push(options);
        position += 1;
    }
    Some(units)
}

/// 隣のキー（q・x・l・c を除き、文字の順）。
fn neighbours(key: char) -> Vec<char> {
    let mut near: Vec<char> = adjacent_keys()
        .get(&key)
        .map(|keys| keys.chars().filter(|k| !RARE_KEYS.contains(*k)).collect())
        .unwrap_or_default();
    near.sort_unstable();
    near.dedup();
    near
}

/// キー列に、打ち間違い1つを逆に当てたもの（Python の `_key_edits`。起き方の順も同じ）。
fn key_edits(keys: &str) -> Vec<(Cause, String)> {
    let chars: Vec<char> = keys.chars().collect();
    let joined = |parts: &[&[char]]| -> String { parts.iter().flat_map(|part| part.iter()).collect() };
    let mut edits = Vec::new();
    for (index, &key) in chars.iter().enumerate() {
        for near in neighbours(key) {
            edits.push((
                Cause::AdjacentKey,
                joined(&[&chars[..index], &[near], &chars[index + 1..]]),
            ));
        }
    }
    for index in 0..chars.len().saturating_sub(1) {
        if chars[index] != chars[index + 1] {
            let swapped = [chars[index + 1], chars[index]];
            edits.push((
                Cause::TransposedKeys,
                joined(&[&chars[..index], &swapped, &chars[index + 2..]]),
            ));
        }
    }
    for index in 0..=chars.len() {
        for key in LETTERS.chars() {
            edits.push((Cause::DroppedKey, joined(&[&chars[..index], &[key], &chars[index..]])));
        }
    }
    for index in 0..chars.len() {
        edits.push((Cause::ExtraKey, joined(&[&chars[..index], &chars[index + 1..]])));
    }
    edits
}

/// 濁点・半濁点・小さい字の組（左の字 → 右の字）。`VOICING_PAIRS` の順、その後に逆向きの組。
fn voicing_partners() -> &'static [(char, char)] {
    static PAIRS: OnceLock<Vec<(char, char)>> = OnceLock::new();
    PAIRS.get_or_init(|| {
        let forward: Vec<(char, char)> = VOICING_PAIRS
            .split_whitespace()
            .filter_map(|pair| {
                let mut chars = pair.chars();
                Some((chars.next()?, chars.next()?))
            })
            .collect();
        let backward = forward.iter().map(|&(a, b)| (b, a));
        forward.iter().copied().chain(backward).collect()
    })
}

/// 仮名の側の打ち間違いを逆に当てたもの（Python の `_kana_edits`）: ッ・ー の打ち忘れ、濁点・小さい字の違い。
fn kana_edits(hira: &str) -> Vec<(Cause, String)> {
    let chars: Vec<char> = hira.chars().collect();
    let with = |index: usize, inserted: Option<char>, skip: usize| -> String {
        chars[..index]
            .iter()
            .copied()
            .chain(inserted)
            .chain(chars[index + skip..].iter().copied())
            .collect()
    };
    let mut edits = Vec::new();
    for index in 1..=chars.len() {
        edits.push((Cause::MissingSokuonLongMark, with(index, Some('っ'), 0)));
        edits.push((Cause::MissingSokuonLongMark, with(index, Some('ー'), 0)));
    }
    for (index, &c) in chars.iter().enumerate() {
        for &(from, to) in voicing_partners() {
            if from == c {
                edits.push((Cause::VoicingSmallKana, with(index, Some(to), 1)));
            }
        }
        for &(large, small, after) in &SMALL_AFTER {
            if large == c && index > 0 && after.contains(chars[index - 1]) {
                edits.push((Cause::VoicingSmallKana, with(index, Some(small), 1)));
            }
        }
    }
    edits
}

/// 仮名として成り立つか（空でなく、平仮名と ー だけ）。
fn plausible(out: &str) -> bool {
    !out.is_empty() && out.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー'))
}

/// 打った平仮名 `hira` → 打ち間違い1つで打てた、意図した平仮名と起き方（Python の `candidates`。
/// 同じ仮名は最初に見つけた起き方だけ）。
pub(crate) fn candidates(hira: &str) -> Vec<(String, Cause)> {
    let mut found: Vec<(String, Cause)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for keys in spellings(hira) {
        for (cause, new) in key_edits(&keys) {
            // 最後が n 1つだと ime_convert は「ん」にするが、実際は次のキーで な行 にもなるので認めない
            if new.ends_with('n') && !new.ends_with("nn") && !keys.ends_with('n') {
                continue;
            }
            let out = ime_convert(&new);
            if out != hira && plausible(&out) && seen.insert(out.clone()) {
                found.push((out, cause));
            }
        }
    }
    for (cause, out) in kana_edits(hira) {
        if out != hira && seen.insert(out.clone()) {
            found.push((out, cause));
        }
    }
    found
}
