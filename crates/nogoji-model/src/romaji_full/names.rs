//! 2語以上の名前（表の「複数語」の節）を英語で残す道（Python の `romaji_full_segment._name_path`・`_open_names`・
//! `_name_edges`。2026-11-25）。
//!
//! 並びの中に、空白1つで区切った語全体の並びが名前（大文字・小文字を問わない）と同じところがあれば、名前の全部の語を
//! 正しい表記で英語として残す道を1本足す（google drive ni → Google Driveに）。名前の辺は格子の中で `Mode::NamesFirst`
//! でだけ使えるので、今までの道は変わらない。

use std::collections::{BTreeMap, BTreeSet};

use super::chars::{lower, to_string, SPACE};
use super::lattice::{Lattice, Mode};
use super::sections::NAME_WORD_SEPARATOR;
use super::segment::{finalize_marks, reading_of, Piece};
use super::table::EnglishTable;

/// 名前を残す道の枠（`MAX_SEGMENTATIONS` の中で取っておく）
pub(super) const MAX_NAME_PATHS: usize = 1;

pub(super) fn is_word_start(run: &[char], position: usize) -> bool {
    position == 0 || run.get(position - 1) == Some(&SPACE)
}

pub(super) fn is_word_end(run: &[char], position: usize) -> bool {
    position == run.len() || run.get(position) == Some(&SPACE)
}

/// 区切りを決めた後の読み（Python の `_reading`）。
pub(super) fn path_reading(run: &[char], path: &[Piece]) -> String {
    reading_of(&finalize_marks(run, path))
}

/// 並びの中の2語以上の名前: 語の頭から、空白1つで区切った語全体の並びが、大文字・小文字を問わず名前の打ち方と
/// 同じもの。始まり → 名前全体の単位（表記は名前の正しい表記。表の順）。小文字にすると長さが変わる字があれば見ない。
pub(super) fn name_edges(run: &[char], names: &EnglishTable) -> BTreeMap<usize, Vec<Piece>> {
    let lowered = lower(run);
    let mut found: BTreeMap<usize, Vec<Piece>> = BTreeMap::new();
    if lowered.len() != run.len() {
        return found;
    }
    for (key, spelling) in names.entries() {
        let key: Vec<char> = key.chars().collect();
        if key.is_empty() || key.len() > lowered.len() {
            continue;
        }
        for start in 0..=lowered.len() - key.len() {
            let end = start + key.len();
            if lowered[start..end] == key[..] && is_word_start(run, start) && is_word_end(run, end) {
                found.entry(start).or_default().push(Piece::name(start, end, spelling));
            }
        }
    }
    found
}

/// 名前を残す道（`MAX_NAME_PATHS` 本まで）。名前を、できるだけ多くの語の分だけ使う道を探し、語ごとの英単語に開く。
/// 名前がない並びと、今までの道（`existing`）のどれかと同じ読みになる道は空。
pub(super) fn name_path(lattice: &Lattice, existing: &[Vec<Piece>]) -> Vec<Vec<Piece>> {
    if !lattice.has_names() {
        return Vec::new();
    }
    let run = lattice.run();
    let others: BTreeSet<String> = existing.iter().map(|path| path_reading(run, path)).collect();
    let mut found = Vec::new();
    for path in lattice.paths(Mode::NamesFirst, MAX_NAME_PATHS) {
        if path.iter().any(|piece| piece.name) {
            let opened = open_names(&path);
            if !others.contains(&path_reading(run, &opened)) {
                found.push(opened);
            }
        }
    }
    found
}

/// 道の名前全体の辺と固定した利用者の語の辺を、語ごとの英単語（`Piece::name`）と、その間の空白の単位に開く。
pub(super) fn open_names(path: &[Piece]) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(path.len());
    for piece in path {
        if !(piece.name || piece.forced) {
            pieces.push(piece.clone());
            continue;
        }
        let mut position = piece.start;
        for (index, word) in piece.output.split(NAME_WORD_SEPARATOR).enumerate() {
            if index > 0 {
                pieces.push(Piece::mark(position, position + 1, SPACE.to_string()));
                position += 1;
            }
            let length = word.chars().count();
            pieces.push(Piece::name(position, position + length, word));
            position += length;
        }
    }
    pieces
}

/// 並びの中の、固定する利用者の語の辺（始まり → 辺。Python の `_forced_pieces`）。空白1つで区切った語全体の並びが、
/// 大文字・小文字を問わず鍵と同じところ。頭から順に、その位置で始まるいちばん語の多い鍵を使う（hono router を hono
/// より先に）。辺は重ならない。小文字にすると長さが変わる字があれば見ない。
pub(super) fn forced_pieces(run: &[char], forced: &EnglishTable) -> BTreeMap<usize, Piece> {
    let mut found = BTreeMap::new();
    let lowered = lower(run);
    if lowered.len() != run.len() || forced.is_empty() {
        return found;
    }
    let mut by_first: BTreeMap<&str, Vec<(Vec<&str>, &str)>> = BTreeMap::new();
    for (key, spelling) in forced.entries() {
        let words: Vec<&str> = key.split(NAME_WORD_SEPARATOR).collect();
        by_first.entry(words[0]).or_default().push((words, spelling));
    }
    for keys in by_first.values_mut() {
        keys.sort_by_key(|(words, _)| std::cmp::Reverse(words.len())); // 安定（同じ語の数は表の順）
    }
    let lowered = to_string(&lowered);
    let words: Vec<&str> = lowered.split(SPACE).collect();
    let mut starts = Vec::with_capacity(words.len());
    let mut position = 0;
    for word in &words {
        starts.push(position);
        position += word.chars().count() + 1;
    }
    let mut index = 0;
    while index < words.len() {
        let key = by_first.get(words[index]).and_then(|keys| {
            keys.iter()
                .find(|(key, _)| words.get(index..index + key.len()) == Some(&key[..]))
        });
        let Some((key, spelling)) = key else {
            index += 1;
            continue;
        };
        let start = starts[index];
        let length: usize = key.iter().map(|word| word.chars().count()).sum::<usize>() + key.len() - 1;
        found.insert(start, Piece::forced(start, start + length, *spelling));
        index += key.len();
    }
    found
}
