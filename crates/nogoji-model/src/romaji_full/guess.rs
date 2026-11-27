//! 表にない英単語の候補をつくる（モデルを使わない）。Python の `romaji_full_guess` と同じ（ユーザー決定 2026-11-24、Q6・Q7）。
//!
//! - 読めない字のまわり（Q6）: ローマ字の単位で覆えない字（vercel の r・l、db）を含む範囲を、英単語として打ったまま
//!   残す候補にする。範囲は語の切れ目で始まって終わり、`MAX_GUESS_CHARS` 字まで。語の終わりの w・ww・www は
//!   それだけを残す
//! - 頭の大文字（Q7）: 頭が大文字の並びは、頭から `HEAD_REACH` 字までの範囲を英単語の候補にする（いつも足す）
//!
//! Q8 の文脈の候補（`context_spans`、`--context-words`）は採らなかったので移さない（2026-11-24 の決定）。
//!
//! 返すのは、(開始, 終わり) と費用の組を、Python の dict と同じ順に並べたもの。

use super::chars::{ends_with_particle, starts_with_particle, SPACE};
use super::kana::romaji_edges;
use crate::romaji::ordered::OrderedMap;

const GUESS_REACH: usize = 4;
const HEAD_REACH: usize = 10;
const MIN_GUESS_CHARS: usize = 2;
const MAX_GUESS_CHARS: usize = 20;
const LAUGH_MARK: char = 'w';
const MAX_LAUGH_CHARS: usize = 3;
const COST_LAUGH_TRAIL: f64 = 0.1;
/// 候補1つの費用は小さく、字ごとの費用を大きくする（助詞を英単語に飲み込む道より、分けて助詞を仮名で残す道が安い）
const COST_GUESS: f64 = 0.1;
const COST_GUESS_CHAR: f64 = 0.1;

/// (開始, 終わり) → 費用。入れた順に並ぶ。
pub type SpanCosts = Vec<((usize, usize), f64)>;

pub(crate) type SpanMap = OrderedMap<(usize, usize), f64>;

/// ローマ字の単位のどれにも覆われない字の位置（空白は除く）。大文字はいつも読めない側。
pub fn dead_positions(run: &[char]) -> Vec<usize> {
    let mut covered = vec![false; run.len()];
    for start in 0..run.len() {
        for (end, _) in romaji_edges(run, start) {
            covered[start..end].iter_mut().for_each(|slot| *slot = true);
        }
    }
    (0..run.len()).filter(|&i| run[i] != SPACE && !covered[i]).collect()
}

/// 続いた読めない字のかたまり (最初, 最後)。
fn atoms(run: &[char]) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for position in dead_positions(run) {
        match found.last_mut() {
            Some(last) if position == last.1 + 1 => last.1 = position,
            _ => found.push((position, position)),
        }
    }
    found
}

/// `position` を含む、空白で区切った語の範囲。
fn word_bounds(run: &[char], position: usize) -> (usize, usize) {
    let start = run[..position].iter().rposition(|&ch| ch == SPACE).map_or(0, |i| i + 1);
    let end = run[position..]
        .iter()
        .position(|&ch| ch == SPACE)
        .map_or(run.len(), |i| position + i);
    (start, end)
}

/// `end` の後ろが語の切れ目か（助詞・敬称・並びの終わり・空白）。
pub fn at_boundary(run: &[char], end: usize) -> bool {
    end == run.len() || run[end] == SPACE || starts_with_particle(run, end)
}

/// `start` の前が語の切れ目か（語の頭か、助詞の直後）。
pub fn starts_at_boundary(run: &[char], start: usize) -> bool {
    start == 0 || run[start - 1] == SPACE || ends_with_particle(run, start)
}

fn cost(start: usize, end: usize) -> f64 {
    COST_GUESS + COST_GUESS_CHAR * (end - start) as f64
}

/// 読めない字のまわりの、英単語の候補の範囲（Q6）。
pub fn guess_spans(run: &[char]) -> SpanCosts {
    guess_map(run).into_entries()
}

pub(crate) fn guess_map(run: &[char]) -> SpanMap {
    let mut spans = laugh_map(run);
    let atoms: Vec<(usize, usize)> = atoms(run)
        .into_iter()
        .filter(|atom| !spans.contains_key(&(atom.0, word_bounds(run, atom.0).1)))
        .collect();
    for (first, &(lo, _)) in atoms.iter().enumerate() {
        let (word_start, word_end) = word_bounds(run, lo);
        for &(_, hi) in &atoms[first..] {
            if hi >= word_end || hi - lo + 1 > MAX_GUESS_CHARS {
                break;
            }
            add_guesses(run, (lo, hi), (word_start, word_end), &mut spans);
        }
    }
    spans
}

/// 語の終わりの w・ww・www（「笑」の w）を、それだけ打ったまま残す範囲。
pub fn laugh_spans(run: &[char]) -> SpanCosts {
    laugh_map(run).into_entries()
}

fn laugh_map(run: &[char]) -> SpanMap {
    let mut spans = SpanMap::new();
    let starts = std::iter::once(0).chain((0..run.len()).filter(|&i| run[i] == SPACE).map(|i| i + 1));
    for word_start in starts {
        let word_end = if word_start < run.len() {
            word_bounds(run, word_start).1
        } else {
            run.len()
        };
        let word = &run[word_start..word_end];
        let trail = word.iter().rev().take_while(|&&ch| ch == LAUGH_MARK).count();
        if 0 < trail && trail <= MAX_LAUGH_CHARS && trail < word.len() {
            spans.insert((word_end - trail, word_end), COST_LAUGH_TRAIL);
        }
    }
    spans
}

/// lo〜hi を覆い、語の切れ目で始まって終わる、`MAX_GUESS_CHARS` 字までの範囲。
///
/// 助詞の直後から始める候補は、読めない字が始まりから `GUESS_REACH` 字以内にあるときだけ。
fn add_guesses(run: &[char], (lo, hi): (usize, usize), (word_start, word_end): (usize, usize), spans: &mut SpanMap) {
    let first_start = word_start.max((hi + 1).saturating_sub(MAX_GUESS_CHARS));
    for start in first_start..=lo {
        if start != word_start && (lo - start > GUESS_REACH || !starts_at_boundary(run, start)) {
            continue;
        }
        for end in hi + 1..=word_end.min(start + MAX_GUESS_CHARS) {
            if end - start >= MIN_GUESS_CHARS && at_boundary(run, end) {
                spans.insert((start, end), cost(start, end));
            }
        }
    }
}

/// 頭が大文字の並びの、頭の英単語の候補の範囲（Q7）。
pub fn head_spans(run: &[char]) -> SpanCosts {
    head_map(run).into_entries()
}

pub(crate) fn head_map(run: &[char]) -> SpanMap {
    let mut spans = SpanMap::new();
    if !run.first().is_some_and(|ch| ch.is_uppercase()) {
        return spans;
    }
    let word_end = word_bounds(run, 0).1;
    for end in MIN_GUESS_CHARS..=word_end.min(1 + HEAD_REACH) {
        if at_boundary(run, end) {
            spans.insert((0, end), cost(0, end));
        }
    }
    spans
}
