//! 空白の向こうが英語の語を英語で残す道（Python の `romaji_full_segment._keep_known_words`・`_choose_kept`・
//! `_trim_ranked`。2026-11-25）。
//!
//! 空白で区切った語全体が仮名になっていて、表にない知っている英単語（`MIN_EXTRA_WORD_CHARS` 字以上で extra_word が
//! 認める語）で、空白1つの向こうの隣の語全体がその道で1つの英単語なら（npm run buildwo… の run）、その語を打ったまま
//! 残す道も足す。`MAX_SEGMENTATIONS` の中の `MAX_KEPT_WORD_PATHS` 件の枠に入れる（費用の大きい道を削る）。

use std::cmp::Ordering;
use std::collections::BTreeSet;

use nogoji_core::ReadingError;

use super::chars::SPACE;
use super::lattice::Lattice;
use super::names::{is_word_end, is_word_start, path_reading};
use super::segment::{ExtraWord, Piece, MAX_SEGMENTATIONS, MIN_EXTRA_WORD_CHARS};
use super::table::EnglishTable;
use crate::romaji::ordered::OrderedMap;

/// 残す道の枠（`MAX_SEGMENTATIONS` の中で取っておく）
const MAX_KEPT_WORD_PATHS: usize = 2;

/// 残す道と、その元の道。
pub(super) type KeptPath = (Vec<Piece>, Vec<Piece>);

/// 英語で残す語。`first` は道の中の語の最初の単位の番号、`count` は語の単位の数。
struct KeptWord {
    first: usize,
    count: usize,
    piece: Piece,
    /// 空白1つの向こうの、語全体の英単語
    neighbours: Vec<Piece>,
}

/// 並べ方: 英語の隣の数が多い順、隣の英単語の字数が多い順、費用の小さい順（Python の組の比べ方）。
type Rank = (isize, isize, f64);

fn rank_cmp(a: &Rank, b: &Rank) -> Ordering {
    a.0.cmp(&b.0)
        .then(a.1.cmp(&b.1))
        .then(a.2.partial_cmp(&b.2).unwrap_or(Ordering::Equal))
}

/// 語を英語で残す道と、その元の道の対を、並べたもの（選ぶのは `choose_kept`）。`paths` は区切りを決める前の道。
pub(super) fn keep_known_words(
    lattice: &Lattice,
    paths: &[Vec<Piece>],
    known_word: ExtraWord,
) -> Result<Vec<KeptPath>, ReadingError> {
    let Some(known) = known_word else {
        return Ok(Vec::new());
    };
    let run = lattice.run();
    let mut found: OrderedMap<Vec<usize>, (Rank, Vec<Piece>, Vec<Piece>)> = OrderedMap::new();
    for path in paths {
        let words = kept_words(run, lattice.table(), known, path)?;
        let mut subsets: Vec<Vec<&KeptWord>> = words.iter().map(|word| vec![word]).collect();
        if words.len() > 1 {
            subsets.push(words.iter().collect());
        }
        for subset in subsets {
            let variant = with_words_kept(path, &subset);
            if !variant.iter().any(Piece::is_kana) {
                continue;
            }
            let neighbours: Vec<&Piece> = subset.iter().flat_map(|word| &word.neighbours).collect();
            let letters: usize = neighbours.iter().map(|n| n.end - n.start).sum();
            let rank: Rank = (
                -(neighbours.len() as isize),
                -(letters as isize),
                lattice.path_cost(&variant),
            );
            let key: Vec<usize> = subset
                .iter()
                .map(|word| word.piece.start)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let better = found
                .get(&key)
                .map_or(true, |current| rank_cmp(&rank, &current.0) == Ordering::Less);
            if better {
                found.insert(key, (rank, variant, path.clone()));
            }
        }
    }
    let mut entries = found.into_values();
    entries.sort_by(|a, b| rank_cmp(&a.0, &b.0));
    Ok(entries
        .into_iter()
        .map(|(_, variant, source)| (variant, source))
        .collect())
}

/// 道で英語で残せる語: 空白で区切った語全体が仮名の単位で、表にない known_word が認める語で、空白1つの向こうの隣の
/// 語全体が1つの英単語の単位。語の一部の英単語は隣とみなさない。
fn kept_words(
    run: &[char],
    table: &EnglishTable,
    known: &dyn Fn(&str) -> Result<bool, ReadingError>,
    path: &[Piece],
) -> Result<Vec<KeptWord>, ReadingError> {
    let whole: Vec<&Piece> = path
        .iter()
        .filter(|p| p.english && is_word_start(run, p.start) && is_word_end(run, p.end))
        .collect();
    let by_end = |end: usize| whole.iter().rev().find(|p| p.end == end).map(|p| (*p).clone());
    let by_start = |start: usize| whole.iter().rev().find(|p| p.start == start).map(|p| (*p).clone());
    let mut words = Vec::new();
    let mut index = 0;
    while index < path.len() {
        let last = word_end_index(path, index);
        let (start, end) = (path[index].start, path[last].end);
        let left = start.checked_sub(1).filter(|&p| is_separator(run, p)).and_then(by_end);
        let right = if is_separator(run, end) {
            by_start(end + 1)
        } else {
            None
        };
        let neighbours: Vec<Piece> = left.into_iter().chain(right).collect();
        let word: String = run[start..end].iter().collect();
        if !neighbours.is_empty() && is_known(&word, table, known)? && path[index..=last].iter().all(Piece::is_kana) {
            words.push(KeptWord {
                first: index,
                count: last - index + 1,
                piece: Piece::new(start, end, word, true),
                neighbours,
            });
        }
        index = last + 1;
    }
    Ok(words)
}

/// 道の `words` の語を、それぞれ英単語の1単位にした道。
fn with_words_kept(path: &[Piece], words: &[&KeptWord]) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(path.len());
    let mut index = 0;
    while index < path.len() {
        match words.iter().find(|word| word.first == index) {
            Some(word) => {
                pieces.push(word.piece.clone());
                index += word.count;
            }
            None => {
                pieces.push(path[index].clone());
                index += 1;
            }
        }
    }
    pieces
}

/// `index` の単位から始まる、空白で区切った語の最後の単位の番号（空白の単位ならそれ自身）。
fn word_end_index(path: &[Piece], index: usize) -> usize {
    if path[index].mark {
        return index;
    }
    let mut last = index;
    while last + 1 < path.len() && !path[last + 1].mark {
        last += 1;
    }
    last
}

fn is_separator(run: &[char], position: usize) -> bool {
    run.get(position) == Some(&SPACE)
}

/// 残す語になれるか。表の語は除く。
fn is_known(
    word: &str,
    table: &EnglishTable,
    known: &dyn Fn(&str) -> Result<bool, ReadingError>,
) -> Result<bool, ReadingError> {
    if table.contains(word) {
        return Ok(false);
    }
    let lowercase = word.chars().all(|ch| ch.is_ascii_lowercase());
    if word.chars().count() < MIN_EXTRA_WORD_CHARS || !lowercase {
        return Ok(false);
    }
    known(word)
}

/// 並べた残す道から、`MAX_KEPT_WORD_PATHS` 本までを先から選ぶ。読みが重なるかは、削った後に残る道と比べる。
/// `reserved` は、ほかに取っておく枠の数（名前を残す道）。`fixed` は必ず残す道（必ず残す2本と名前を残す道）。
pub(super) fn choose_kept(
    run: &[char],
    ranked: &[Vec<Piece>],
    fixed: &[Vec<Piece>],
    candidates: Vec<KeptPath>,
    reserved: usize,
) -> Vec<KeptPath> {
    let mut kept: Vec<KeptPath> = Vec::new();
    for candidate in candidates {
        if kept.len() == MAX_KEPT_WORD_PATHS {
            break;
        }
        let mut trial = kept.clone();
        trial.push(candidate);
        let mut others = trim_ranked(ranked, &trial, reserved);
        others.extend(fixed.iter().cloned());
        others.extend(kept.iter().map(|(variant, _)| variant.clone()));
        let readings: BTreeSet<String> = others.iter().map(|path| path_reading(run, path)).collect();
        let candidate_reading = trial.last().map(|(variant, _)| path_reading(run, variant));
        if candidate_reading.is_some_and(|reading| !readings.contains(&reading)) {
            kept = trial;
        }
    }
    kept
}

/// 上限の中に残す道と名前を残す道（`reserved` 本）の枠を取る: 費用の大きい ranked の尻を削る。残す道の元になった道は
/// 削らない。
pub(super) fn trim_ranked(ranked: &[Vec<Piece>], kept: &[KeptPath], reserved: usize) -> Vec<Vec<Piece>> {
    let is_source = |path: &Vec<Piece>| kept.iter().any(|(_, source)| source == path);
    let ranked_sources = ranked.iter().filter(|path| is_source(path)).count();
    let room = MAX_SEGMENTATIONS
        .saturating_sub(kept.len())
        .saturating_sub(reserved)
        .saturating_sub(ranked_sources);
    let mut taken = 0;
    let mut chosen = Vec::new();
    for path in ranked {
        if is_source(path) {
            chosen.push(path.clone());
        } else if taken < room {
            taken += 1;
            chosen.push(path.clone());
        }
    }
    chosen
}
