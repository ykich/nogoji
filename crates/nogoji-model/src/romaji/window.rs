//! 窓（英字と左右の1語）の読み方、キー列への編集、候補の作り方。Python の `romaji_fix` の 3・4 と同じ。
//!
//! 結果を Python と同じにするため、候補を入れる順（Python の dict の順）と、同点の選び方を同じにしている。

use super::change::{change_key, compare_replaced, replaced_text, ChangeKey};
use super::kana::{ime_convert, to_keys, HATSUON_KEYS, VOWELS};
use super::keyboard::adjacent_keys;
use super::ordered::OrderedMap;
use super::scripts::{latin_scripts, Script};
use super::spans::{keys_to_kana, split_latin_run, to_ascii_letters};
use super::vowel_rest::vowel_rest_layouts;
use crate::zenz_text::to_katakana;
use nogoji_core::{has_kanji, Span};

// 打ち間違いの逆向きの編集の費用（対数確率と同じ単位: nats）
pub const COST_ADJACENT: f64 = 2.0;
pub const COST_DROPPED: f64 = 2.0;
pub const COST_DROPPED_CONSONANT: f64 = 3.0;
pub const COST_DOUBLED: f64 = 2.0;
pub const COST_TRANSPOSED: f64 = 2.0;
pub const COST_STRAY: f64 = 4.0;
pub const COST_KANJI_REVERT: f64 = 2.0;
const INSERT_KEYS: &str = "abcdefghijklmnopqrstuvwxyz";
/// 編集してよいのは、英字の位置とその前後この数のキーまで
pub const EDIT_REACH: usize = 1;
pub const DEFAULT_MAX_DISTANCE: usize = 1;
/// 「変わっていないキーの数」の初期値（Python の 1 << 30）
pub const UNCHANGED: usize = 1 << 30;

/// 英字の左右に隣接する語。`converted` は、表記が読みの仮名と違う（漢字・片仮名を含む）か。
#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    pub start: usize,
    pub end: usize,
    pub surface: String,
    /// 平仮名
    pub readings: Vec<String>,
    pub converted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NeighbourOption {
    /// `None` = 表記のまま残す（窓に入れない）
    pub keys: Option<String>,
    pub cost: f64,
    /// keys が打つ仮名
    pub kana: String,
    /// 漢字・片仮名の語を読みに戻した
    pub reverted: bool,
    /// 読みに戻した語が片仮名だけ（漢字なし）。片仮名で書き直すだけで、変換にはかけない
    pub katakana: bool,
}

impl NeighbourOption {
    pub(super) fn keep() -> Self {
        Self {
            keys: None,
            cost: 0.0,
            kana: String::new(),
            reverted: false,
            katakana: false,
        }
    }
}

/// 読みを打つキー列。末尾の「ん」は、後ろに子音が続けば n 1つでも打てるので両方。
pub fn reading_keys(reading: &str) -> Vec<String> {
    let Some(keys) = to_keys(reading) else {
        return Vec::new();
    };
    let mut variants = vec![keys.clone()];
    if let Some(single) = keys.strip_suffix('n').filter(|_| keys.ends_with(HATSUON_KEYS)) {
        variants.push(single.to_string());
    }
    variants
}

fn push_unique_option(options: &mut Vec<NeighbourOption>, option: NeighbourOption) {
    if !options.contains(&option) {
        options.push(option);
    }
}

pub fn neighbour_options(neighbour: Option<&Neighbour>) -> Vec<NeighbourOption> {
    let Some(neighbour) = neighbour else {
        return vec![NeighbourOption::keep()];
    };
    if !neighbour.converted {
        let reading = neighbour.readings.first().cloned().unwrap_or_default();
        let options: Vec<NeighbourOption> = reading_keys(&reading)
            .into_iter()
            .map(|keys| NeighbourOption {
                keys: Some(keys),
                cost: 0.0,
                kana: reading.clone(),
                reverted: false,
                katakana: false,
            })
            .collect();
        return if options.is_empty() {
            vec![NeighbourOption::keep()]
        } else {
            options
        };
    }
    let mut options = vec![NeighbourOption::keep()];
    let katakana = !has_kanji(&neighbour.surface);
    for reading in &neighbour.readings {
        for keys in reading_keys(reading) {
            let option = NeighbourOption {
                keys: Some(keys),
                cost: COST_KANJI_REVERT,
                kana: reading.clone(),
                reverted: true,
                katakana,
            };
            push_unique_option(&mut options, option);
        }
    }
    options
}

/// 窓 text[start..end] の1つの読み方。pre と post はキー列（半角の英字）、core は英単語として残す部分。
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub start: usize,
    pub end: usize,
    pub pre: String,
    pub core: String,
    pub post: String,
    pub pre_focus: (usize, usize),
    pub post_focus: (usize, usize),
    pub cost: f64,
    /// 隣の漢字・片仮名の語を読みに戻した（候補は仮名漢字変換にかける）
    pub reverted: bool,
    /// 元が仮名だった隣の語（読みに戻した語は含めない）
    pub left_kana: String,
    pub left_keys: usize,
    pub right_kana: String,
    pub right_keys: usize,
    /// pre の先頭から、編集で変わっていないキーの数
    pub head_kept: usize,
    /// 右隣の語を含むキー列の末尾から、編集で変わっていないキーの数
    pub tail_kept: usize,
    /// 英字だった部分を書く文字種（作る順）
    pub scripts: Vec<Script>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub layout: Layout,
    /// 窓の置き換え後（仮名と残した英単語）
    pub kana: String,
    /// zenz に渡す読み（片仮名と英単語）
    pub reading: String,
    pub cost: f64,
}

impl Candidate {
    /// 元の文との違い（同じ文になる候補を見分ける鍵）。
    pub fn change(&self, chars: &[char]) -> ChangeKey {
        let kana: Vec<char> = self.kana.chars().collect();
        change_key(chars, self.layout.start, self.layout.end, &kana)
    }

    /// 文全体を置き換えた結果（記録・表示用。候補づくりの中では組み立てない）。
    pub fn replaced(&self, chars: &[char]) -> String {
        let kana: Vec<char> = self.kana.chars().collect();
        replaced_text(chars, self.layout.start, self.layout.end, &kana)
    }
}

pub fn focus_range(lo: usize, hi: usize, length: usize, reach: usize) -> (usize, usize) {
    (lo.saturating_sub(reach), length.min(hi + reach))
}

fn len(text: &str) -> usize {
    text.chars().count()
}

/// 窓のキー列の組み立て（pre と post、編集してよい範囲）。
struct Keys {
    pre: String,
    post: String,
    pre_focus: (usize, usize),
    post_focus: (usize, usize),
}

fn window_keys(left_keys: &str, right_keys: &str, split: &(String, String, String)) -> Keys {
    let (prefix, core, suffix) = split;
    let pre = format!("{left_keys}{prefix}{}", if core.is_empty() { right_keys } else { "" });
    let post = if core.is_empty() {
        String::new()
    } else {
        format!("{suffix}{right_keys}")
    };
    let pre_hi = len(left_keys) + len(prefix);
    let pre_focus = if prefix.is_empty() {
        (0, 0)
    } else {
        focus_range(len(left_keys), pre_hi, len(&pre), EDIT_REACH)
    };
    let post_focus = if suffix.is_empty() {
        (0, 0)
    } else {
        focus_range(0, len(suffix), len(&post), EDIT_REACH)
    };
    Keys {
        pre,
        post,
        pre_focus,
        post_focus,
    }
}

/// 1つの読み方。隣の語の仮名が、英字とつながって別の仮名に変わる読み方は成り立たないので `None`。
pub(super) fn make_layout(
    left: &NeighbourOption,
    right: &NeighbourOption,
    split: &(String, String, String),
    span: (usize, usize),
) -> Option<Layout> {
    let left_keys = left.keys.as_deref().unwrap_or("");
    let right_keys = right.keys.as_deref().unwrap_or("");
    let keys = window_keys(left_keys, right_keys, split);
    let core = &split.1;
    // 例: 「k」+「あ」は「か」になるので、「kあ」を k と a で打ったとは読めない
    if !ime_convert(&keys.pre).starts_with(&left.kana) {
        return None;
    }
    let tail_keys = if core.is_empty() { &keys.pre } else { &keys.post };
    if !ime_convert(tail_keys).ends_with(&right.kana) {
        return None;
    }
    let left_kana = if left.reverted {
        String::new()
    } else {
        left.kana.clone()
    };
    let right_kana = if right.reverted {
        String::new()
    } else {
        right.kana.clone()
    };
    Some(Layout {
        start: span.0,
        end: span.1,
        pre: keys.pre,
        core: core.clone(),
        post: keys.post,
        pre_focus: keys.pre_focus,
        post_focus: keys.post_focus,
        cost: left.cost + right.cost,
        // 漢字を含む語を読みに戻したときだけ、仮名漢字変換にかける
        reverted: (left.reverted && !left.katakana) || (right.reverted && !right.katakana),
        left_keys: if left_kana.is_empty() { 0 } else { len(left_keys) },
        right_keys: if right_kana.is_empty() { 0 } else { len(right_keys) },
        left_kana,
        right_kana,
        head_kept: UNCHANGED,
        tail_kept: UNCHANGED,
        scripts: vec![Script::Hiragana],
    })
}

/// 英字の並び span と隣の語から、窓の読み方をすべて作る。元の文と同じにしかならない読み方は除く。
pub fn layouts_for(chars: &[char], span: Span, left: Option<&Neighbour>, right: Option<&Neighbour>) -> Vec<Layout> {
    let run: Vec<char> = chars[span.start..span.end].to_vec();
    let ascii_run = to_ascii_letters(&run.iter().collect::<String>());
    let scripts = latin_scripts(chars, span);
    // 分け方は隣の語の選択肢によらないので、1回だけ作る
    let splits = split_latin_run(&ascii_run);
    let mut layouts = Vec::new();
    for left_option in neighbour_options(left) {
        for right_option in neighbour_options(right) {
            let left_end = match (&left_option.keys, left) {
                (Some(_), Some(n)) => n.start,
                _ => span.start,
            };
            let right_start = match (&right_option.keys, right) {
                (Some(_), Some(n)) => n.end,
                _ => span.end,
            };
            for (prefix, core, suffix) in &splits {
                if *core == ascii_run {
                    continue;
                }
                // キーは半角の小文字。残す英単語は、利用者が書いたままの字（全角なら全角）
                let core_start = len(prefix);
                let original_core: String = run[core_start..core_start + len(core)].iter().collect();
                let split = (prefix.clone(), original_core, suffix.clone());
                if let Some(mut layout) = make_layout(&left_option, &right_option, &split, (left_end, right_start)) {
                    // 片仮名の語を読みに戻したら、その語も英字だった部分も片仮名で書く
                    let forced = left_option.katakana || right_option.katakana;
                    layout.scripts = if forced {
                        vec![Script::Katakana]
                    } else {
                        scripts.clone()
                    };
                    layouts.push(layout);
                }
            }
        }
    }
    // 子音だけ先に確定して母音が抜けた形（kういう）の読み方（Rust だけ。`vowel_rest`）
    layouts.extend(vowel_rest_layouts(chars, span, &ascii_run, left, right, &scripts));
    layouts
}

/// 編集1回の結果（新しいキー列, 費用, 長さの増減, 先頭から変わっていないキーの数, 末尾から変わっていないキーの数）。
pub type EditVariant = (String, f64, isize, usize, usize);

fn with_key(keys: &[char], index: usize, replacement: &[char], skip: usize) -> String {
    keys[..index]
        .iter()
        .chain(replacement)
        .chain(&keys[index + skip..])
        .collect()
}

/// keys[lo..hi] に掛かる編集1回の結果。同じ結果は安いほう1つ（並びは最初に出た順）。
pub fn edit_variants(keys: &str, lo: usize, hi: usize) -> Vec<EditVariant> {
    let chars: Vec<char> = keys.chars().collect();
    let size = chars.len();
    let mut best: OrderedMap<String, (f64, isize, usize, usize)> = OrderedMap::new();
    let mut offer = |new: String, cost: f64, delta: isize, head: usize, tail: usize| {
        if new != keys {
            best.insert_if_cheaper(new, (cost, delta, head, tail), |v| v.0);
        }
    };
    for index in lo..hi {
        let neighbours = adjacent_keys().get(&chars[index]).cloned().unwrap_or_default();
        for neighbour in neighbours.chars() {
            offer(
                with_key(&chars, index, &[neighbour], 1),
                COST_ADJACENT,
                0,
                index,
                size - index - 1,
            );
        }
        let doubled = (index > 0 && chars[index - 1] == chars[index]) || chars.get(index + 1) == Some(&chars[index]);
        let cost = if doubled { COST_DOUBLED } else { COST_STRAY };
        offer(with_key(&chars, index, &[], 1), cost, -1, index, size - index - 1);
    }
    for index in lo..=hi {
        for key in INSERT_KEYS.chars() {
            let cost = if VOWELS.contains(key) {
                COST_DROPPED
            } else {
                COST_DROPPED_CONSONANT
            };
            offer(with_key(&chars, index, &[key], 0), cost, 1, index, size - index);
        }
    }
    for index in lo.saturating_sub(1)..hi.min(size.saturating_sub(1)) {
        let swapped = with_key(&chars, index, &[chars[index + 1], chars[index]], 2);
        offer(swapped, COST_TRANSPOSED, 0, index, size - index - 2);
    }
    best.into_entries()
        .into_iter()
        .map(|(new, (cost, delta, head, tail))| (new, cost, delta, head, tail))
        .collect()
}

fn shifted(focus: (usize, usize), delta: isize) -> (usize, usize) {
    let hi = focus.1.saturating_add_signed(delta);
    (focus.0, focus.0.max(hi))
}

/// layout の pre か post に、編集を1回加えた読み方。変わっていないキーの数も更新する。
fn edit_layout(layout: &Layout) -> Vec<Layout> {
    let tail_is_pre = layout.core.is_empty();
    let mut edited = Vec::new();
    for is_pre in [true, false] {
        let (keys, focus) = if is_pre {
            (&layout.pre, layout.pre_focus)
        } else {
            (&layout.post, layout.post_focus)
        };
        if focus.0 >= focus.1 {
            continue;
        }
        for (new, cost, delta, head, tail) in edit_variants(keys, focus.0, focus.1) {
            let mut next = layout.clone();
            next.cost = layout.cost + cost;
            if is_pre {
                next.pre = new;
                next.pre_focus = shifted(focus, delta);
                next.head_kept = layout.head_kept.min(head);
            } else {
                next.post = new;
                next.post_focus = shifted(focus, delta);
            }
            if is_pre == tail_is_pre {
                next.tail_kept = layout.tail_kept.min(tail);
            }
            edited.push(next);
        }
    }
    edited
}

/// 候補の、英字だった部分（元が仮名で編集されなかった隣の語の部分を除く）を片仮名にする。元の文と同じになれば `None`。
fn in_katakana(chars: &[char], candidate: &Candidate) -> Option<Candidate> {
    let (head, tail) = protected_kana(candidate);
    let kana: Vec<char> = candidate.kana.chars().collect();
    let middle: String = kana[len(&head)..kana.len() - len(&tail)].iter().collect();
    let written = format!("{head}{}{tail}", to_katakana(&middle));
    let candidate = Candidate {
        kana: written,
        ..candidate.clone()
    };
    (!candidate.change(chars).is_unchanged()).then_some(candidate)
}

/// layout から作れる候補を、英字だった部分の文字種（layout.scripts）ごとに作る（平仮名が先）。
fn to_candidates(chars: &[char], layout: &Layout) -> Vec<Candidate> {
    let (Some(pre), Some(post)) = (keys_to_kana(&layout.pre), keys_to_kana(&layout.post)) else {
        return Vec::new();
    };
    let kana = format!("{pre}{}{post}", layout.core);
    let reading = format!("{}{}{}", to_katakana(&pre), layout.core, to_katakana(&post));
    let base = Candidate {
        layout: layout.clone(),
        kana,
        reading,
        cost: layout.cost,
    };
    layout
        .scripts
        .iter()
        .filter_map(|script| match script {
            Script::Hiragana => Some(base.clone()),
            Script::Katakana => in_katakana(chars, &base),
        })
        .filter(|candidate| !candidate.change(chars).is_unchanged())
        .collect()
}

/// layout に max_distance 回までの編集を加え、英字が残らない候補を返す（同じ結果は安いほう）。
pub fn expand_layout(chars: &[char], layout: &Layout, max_distance: usize) -> Vec<Candidate> {
    let key = |l: &Layout| (l.pre.clone(), l.post.clone());
    let mut frontier: OrderedMap<(String, String), Layout> = OrderedMap::new();
    frontier.insert(key(layout), layout.clone());
    let mut seen = frontier.clone();
    for _ in 0..max_distance {
        let mut next: OrderedMap<(String, String), Layout> = OrderedMap::new();
        for current in frontier.values() {
            for edited in edit_layout(current) {
                let k = key(&edited);
                if seen.get(&k).map_or(true, |old| edited.cost < old.cost) {
                    seen.insert(k.clone(), edited.clone());
                    next.insert(k, edited);
                }
            }
        }
        frontier = next;
    }
    let mut best: OrderedMap<ChangeKey, Candidate> = OrderedMap::new();
    for current in seen.values() {
        for candidate in to_candidates(chars, current) {
            best.insert_if_cheaper(candidate.change(chars), candidate, |c| c.cost);
        }
    }
    best.into_values()
}

/// 置き換え後の文どうしの比較（文全体は組み立てない）。
fn by_replaced(chars: &[char], a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
    let (ka, kb): (Vec<char>, Vec<char>) = (a.kana.chars().collect(), b.kana.chars().collect());
    compare_replaced(
        chars,
        (a.layout.start, a.layout.end, &ka),
        (b.layout.start, b.layout.end, &kb),
    )
}

/// 費用の小さい順。同じ費用の中では、英単語の分け方（core）ごとに1つずつ交互に並べる。
/// 同じ費用・同じ順位の中は、置き換え後の文の字の順（Python と同じ）。
pub fn interleaved(chars: &[char], mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.sort_by(|a, b| a.cost.total_cmp(&b.cost).then_with(|| by_replaced(chars, a, b)));
    let mut rank: std::collections::HashMap<(u64, usize, usize, String), usize> = std::collections::HashMap::new();
    let mut keyed: Vec<(usize, Candidate)> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let group = (
            candidate.cost.to_bits(),
            candidate.layout.start,
            candidate.layout.end,
            candidate.layout.core.clone(),
        );
        let entry = rank.entry(group).or_insert(0);
        keyed.push((*entry, candidate));
        *entry += 1;
    }
    keyed.sort_by(|(rank_a, a), (rank_b, b)| {
        a.cost
            .total_cmp(&b.cost)
            .then(rank_a.cmp(rank_b))
            .then_with(|| by_replaced(chars, a, b))
    });
    keyed.into_iter().map(|(_, candidate)| candidate).collect()
}

/// すべての読み方の候補をまとめ、同じ結果の文は費用の小さいほうを残す。並びは `interleaved`。
pub fn gather_candidates(chars: &[char], layouts: &[Layout], max_distance: usize) -> Vec<Candidate> {
    let mut best: OrderedMap<ChangeKey, Candidate> = OrderedMap::new();
    for layout in layouts {
        for candidate in expand_layout(chars, layout, max_distance) {
            best.insert_if_cheaper(candidate.change(chars), candidate, |c| c.cost);
        }
    }
    interleaved(chars, best.into_values())
}

fn prefix_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn suffix_chars(text: &str, count: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(count)..].iter().collect()
}

/// 左隣の仮名の語のうち、編集で変わらなかったキーが打つ仮名（候補 kana の先頭に、そのまま残っている部分）。
pub fn protected_head(pre: &str, kept: usize, left_keys: usize, left_kana: &str, kana: &str) -> String {
    for cut in (1..=kept.min(left_keys)).rev() {
        let keys = prefix_chars(pre, cut);
        let head = ime_convert(&keys);
        if left_kana.starts_with(&head) && kana.starts_with(&head) && keys_to_kana(&keys).is_some() {
            return head;
        }
    }
    String::new()
}

/// 右隣の仮名の語のうち、編集で変わらなかったキーが打つ仮名（候補 kana の末尾に残っている部分）。
pub fn protected_tail(keys: &str, kept: usize, right_keys: usize, right_kana: &str, kana: &str) -> String {
    for cut in (1..=kept.min(right_keys)).rev() {
        let tail_keys = suffix_chars(keys, cut);
        let tail = ime_convert(&tail_keys);
        if right_kana.ends_with(&tail) && kana.ends_with(&tail) && keys_to_kana(&tail_keys).is_some() {
            return tail;
        }
    }
    String::new()
}

/// 候補の窓の先頭と末尾で、仮名のまま残すべき部分（元が仮名で、編集されなかったところ）。
pub fn protected_kana(candidate: &Candidate) -> (String, String) {
    let layout = &candidate.layout;
    let head = protected_head(
        &layout.pre,
        layout.head_kept,
        layout.left_keys,
        &layout.left_kana,
        &candidate.kana,
    );
    let tail_keys = if layout.core.is_empty() {
        &layout.pre
    } else {
        &layout.post
    };
    let rest: String = candidate.kana.chars().skip(len(&head)).collect();
    let tail = protected_tail(
        tail_keys,
        layout.tail_kept,
        layout.right_keys,
        &layout.right_kana,
        &rest,
    );
    (head, tail)
}

/// 変換した表記 surface が、仮名のまま残すべき head（窓の先頭）と tail（末尾）を残しているか。
///
/// head と tail は `protected_kana` が候補の仮名から作るので、候補の仮名の先頭・末尾にかならずある。
/// ないとき（作り方の誤り）は、変換した表記を使わない側に倒す（Python は例外にする）。
pub fn keeps_kana_parts(surface: &str, kana: &str, head: &str, tail: &str) -> bool {
    if !(kana.starts_with(head) && kana.ends_with(tail)) {
        return false;
    }
    surface.starts_with(head) && surface.ends_with(tail) && len(surface) >= len(head) + len(tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_protected_head_is_the_kana_typed_by_keys_before_the_first_edit() {
        // Python の test_the_protected_head_* と同じ例
        assert_eq!(protected_head("kokoiwa", 4, 6, "こころ", "ここいわ"), "ここ");
        assert_eq!(protected_head("kokorowa", 6, 6, "こころ", "こころわ"), "こころ");
        assert_eq!(protected_head("rokorowa", 0, 6, "こころ", "ろころわ"), "");
        assert_eq!(protected_head("kanode", 3, 3, "かん", "かので"), "か");
    }

    #[test]
    fn the_protected_tail_is_the_kana_typed_by_keys_after_the_last_edit() {
        assert_eq!(protected_tail("kakoro", 4, 4, "ころ", "かころ"), "ころ");
        assert_eq!(protected_tail("kakiro", 2, 4, "ころ", "かきろ"), "ろ");
        assert_eq!(protected_tail("ka", 1, 1, "あ", "か"), "");
    }

    #[test]
    fn converted_surfaces_keep_the_kana_parts() {
        assert!(keeps_kana_parts("よく川", "よくかわ", "よく", ""));
        assert!(!keeps_kana_parts("良く川", "よくかわ", "よく", ""));
        assert!(keeps_kana_parts("よくかわ", "よくかわ", "よく", ""));
        // 守る部分が候補の仮名にない（作り方の誤り）ときは、変換した表記を使わない
        assert!(!keeps_kana_parts("よく川", "かわ", "よく", ""));
    }

    fn simple_layout(pre_focus: (usize, usize), cost: f64, scripts: Vec<Script>) -> Layout {
        Layout {
            start: 1,
            end: 2,
            pre: "ka".into(),
            core: String::new(),
            post: String::new(),
            pre_focus,
            post_focus: (0, 0),
            cost,
            reverted: false,
            left_kana: String::new(),
            left_keys: 0,
            right_kana: String::new(),
            right_keys: 0,
            head_kept: UNCHANGED,
            tail_kept: UNCHANGED,
            scripts,
        }
    }

    #[test]
    fn equal_cost_duplicates_keep_the_one_that_came_first() {
        // 仕様（Python と同じ）: 同じ結果の文で費用も同じなら、先に作った候補を残す
        let chars: Vec<char> = "あkい".chars().collect();
        let first = simple_layout((0, 0), 2.0, vec![Script::Hiragana]);
        let second = simple_layout((0, 1), 2.0, vec![Script::Hiragana]);
        let found = gather_candidates(&chars, &[first.clone(), second], 0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].layout, first);
    }

    #[test]
    fn equal_cost_scripts_keep_hiragana_first() {
        let chars: Vec<char> = "あkい".chars().collect();
        let layout = simple_layout((0, 0), 0.0, vec![Script::Hiragana, Script::Katakana]);
        let kana: Vec<String> = to_candidates(&chars, &layout).into_iter().map(|c| c.kana).collect();
        assert_eq!(kana, vec!["か", "カ"]);
    }

    #[test]
    fn a_very_long_latin_run_makes_few_candidates_quickly() {
        // 「あ」+ a×1000 + X + a×1000 +「い」。分け方は前後 4 字まで、候補は文全体を持たない
        let text = format!("あ{}X{}い", "a".repeat(1000), "a".repeat(1000));
        let chars: Vec<char> = text.chars().collect();
        let started = std::time::Instant::now();
        let layouts = layouts_for(&chars, Span::new(1, 2002), None, None);
        let candidates = gather_candidates(&chars, &layouts, DEFAULT_MAX_DISTANCE);
        // release で約 0.2 秒、debug で約 3 秒（全部作ってから捨てていた頃は、メモリが数 GB になった）
        assert!(started.elapsed().as_secs_f64() < 15.0, "{:?}", started.elapsed());
        assert!(layouts.len() <= (MAX_AFFIX + 1) * (MAX_AFFIX + 1));
        assert!(!candidates.is_empty());
    }

    const MAX_AFFIX: usize = crate::romaji::spans::MAX_AFFIX_CHARS;

    #[test]
    fn a_hatsuon_before_a_consonant_may_be_a_single_n() {
        let left = Neighbour {
            start: 0,
            end: 2,
            surface: "かん".into(),
            readings: vec!["かん".into()],
            converted: false,
        };
        let keys: Vec<Option<String>> = neighbour_options(Some(&left)).into_iter().map(|o| o.keys).collect();
        assert_eq!(keys, vec![Some("kann".to_string()), Some("kan".to_string())]);
    }
}
