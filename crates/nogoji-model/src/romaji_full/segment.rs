//! ローマ字の並びを、仮名・英単語・（表にない）英単語に分ける。モデルを使わない。Python の `romaji_full_segment` と同じ。
//!
//! 分け方（`segment`）: 位置を節点にした格子の道（`lattice`）。
//! - ローマ字の1単位。費用は nn の曖昧さだけ
//! - 表の語。正しい表記で残す。費用 `COST_TABLE_WORD`（わずか）
//! - 表にない英単語（extra_word。Sudachi 辞書）と、読めない字のまわりの推測。打ったまま残す
//! - どれでも覆えない字があれば、道はない（並び全体を触らない）
//!
//! 返す道: 費用の小さい `MAX_SEGMENTATIONS` 件に、「表の語をできるだけ仮名にする道」と「できるだけ英語で残す道」を
//! 上限とは別に足す。上限の中に、空白の向こうが英語の語を英語で残す道（`kept`）と、2語以上の名前を残す道（`names`）の
//! 枠を取る。コマンドの形の道具の名前は打ったまま（`command`）。英語の文かは `phrase`。区切りの字（mark）:
//! - 並びの中の空白は、両側が英単語なら残す。片側でも仮名なら落とす（ユーザー決定 2026-11-24）
//! - "-" は、隣の一方が英単語なら "-" のまま残す（llama-server）。仮名どうしの間なら長音の「ー」
//! - 区切りの字は zenz に渡す読みに入れず、変換の後で英単語の隣に戻す（`Segmentation::restore_marks`）

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use nogoji_core::ReadingError;
use thiserror::Error;

use super::chars::to_string;
use super::command::typed_names_in_command_form;
use super::guess::{guess_map, head_map, SpanMap};
use super::kept::{choose_kept, keep_known_words, trim_ranked};
use super::lattice::{Lattice, Mode};
use super::names::{forced_pieces, name_path, open_names};
use super::sections::bundled_sections;
use super::table::EnglishTable;
use crate::romaji::ordered::OrderedMap;
use crate::zenz_text::to_katakana;

pub use super::phrase::looks_like_english_phrase;

const HYPHEN: char = '-';
pub const MAX_SEGMENTATIONS: usize = 8;
/// これより長い並びは分けない（時間と記憶の上限。長い貼り付けなど）
pub const MAX_RUN_CHARS: usize = 300;
/// 表にない英単語として使う最短の字数（Sudachi には NO・TO などの短い略語が多い）
pub const MIN_EXTRA_WORD_CHARS: usize = 3;
/// 空白で区切った並びが英語の文かを見るときの、短い英単語。助詞と同じ綴りの no・to などは入れない
pub const ENGLISH_FUNCTION_WORDS: [&str; 43] = [
    "i", "a", "an", "the", "of", "in", "on", "at", "is", "it", "be", "am", "are", "was", "me", "we", "he", "she",
    "you", "my", "by", "up", "us", "or", "if", "as", "so", "do", "not", "and", "for", "with", "this", "that", "have",
    "has", "can", "will", "just", "get", "got", "let", "see",
];

/// 表にない英単語か（Sudachi 辞書など）を答える関数。`None` なら表にない英単語を使わない。
pub type ExtraWord<'a> = Option<&'a dyn Fn(&str) -> Result<bool, ReadingError>>;

/// 分けられなかった。
#[derive(Debug, Error)]
pub enum SegmentError {
    #[error("並びが長すぎる: {chars} 字（上限 {MAX_RUN_CHARS}）")]
    TooLong { chars: usize },
    #[error(transparent)]
    Reading(#[from] ReadingError),
}

pub fn is_function_word(word: &str) -> bool {
    ENGLISH_FUNCTION_WORDS.contains(&word)
}

/// 分け方の1つの部分。位置は並びの中の文字の番号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub start: usize,
    pub end: usize,
    /// 平仮名、英単語の表記、または区切りの字（mark）
    pub output: String,
    pub english: bool,
    pub mark: bool,
    /// 2語以上の名前（表の「複数語」の節）の語か、名前全体の辺（格子の中だけ）
    pub name: bool,
    /// 利用者の語の、英語に固定した辺（格子の中だけ。道にしたあと語ごとの `name` に開く）
    pub forced: bool,
}

impl Piece {
    pub fn new(start: usize, end: usize, output: impl Into<String>, english: bool) -> Self {
        Self {
            start,
            end,
            output: output.into(),
            english,
            mark: false,
            name: false,
            forced: false,
        }
    }

    /// 2語以上の名前の語（英単語）か、名前全体の辺。
    pub fn name(start: usize, end: usize, output: impl Into<String>) -> Self {
        Self {
            name: true,
            ..Self::new(start, end, output, true)
        }
    }

    /// 利用者の語の、英語に固定した辺（`segment_forced`）。
    pub fn forced(start: usize, end: usize, output: impl Into<String>) -> Self {
        Self {
            forced: true,
            ..Self::new(start, end, output, true)
        }
    }

    pub fn mark(start: usize, end: usize, output: impl Into<String>) -> Self {
        Self {
            mark: true,
            ..Self::new(start, end, output, false)
        }
    }

    pub fn is_kana(&self) -> bool {
        !self.english && !self.mark
    }
}

/// 読み（zenz に渡す）。仮名は片仮名、英単語はそのまま、区切りの字は入れない。
pub fn reading_of(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .filter(|p| !p.mark)
        .map(|p| {
            if p.english {
                p.output.clone()
            } else {
                to_katakana(&p.output)
            }
        })
        .collect()
}

/// 分け方1つ。
#[derive(Debug, Clone, PartialEq)]
pub struct Segmentation {
    pub pieces: Vec<Piece>,
    pub cost: f64,
    /// 表の語なのに、ローマ字として仮名にした数
    pub converted_table_words: usize,
}

impl Segmentation {
    pub fn reading(&self) -> String {
        reading_of(&self.pieces)
    }

    pub fn english_words(&self) -> Vec<&str> {
        self.pieces
            .iter()
            .filter(|p| p.english)
            .map(|p| p.output.as_str())
            .collect()
    }

    /// 変換の出力に、区切りの字を英単語の隣に戻す。英単語が順に見つからなければ `None`。
    pub fn restore_marks(&self, output: &str) -> Option<String> {
        let mut chars: Vec<char> = output.chars().collect();
        let mut spans = Vec::new();
        let mut cursor = 0;
        for word in self.english_words() {
            let word: Vec<char> = word.chars().collect();
            let found = find_from(&chars, &word, cursor)?;
            spans.push((found, found + word.len()));
            cursor = found + word.len();
        }
        let mut inserts = Vec::new();
        for (index, piece) in self.pieces.iter().enumerate().filter(|(_, p)| p.mark) {
            inserts.push((self.mark_position(index, &spans)?, piece.output.clone()));
        }
        // 後ろの位置から入れる。同じ位置どうしは元の順に入れるので、後の区切りの字が前に来る
        // （Python の sorted(reverse=True) は安定なので同じ）
        inserts.sort_by_key(|insert| std::cmp::Reverse(insert.0));
        for (position, mark) in inserts {
            chars.splice(position..position, mark.chars());
        }
        Some(to_string(&chars))
    }

    /// index 番目の区切りの字を入れる位置: 前が英単語ならその後ろ、そうでなければ次の英単語の前。
    fn mark_position(&self, index: usize, spans: &[(usize, usize)]) -> Option<usize> {
        let before: Vec<&Piece> = self.pieces[..index].iter().filter(|p| !p.mark).collect();
        let english_before = before.iter().filter(|p| p.english).count();
        if before.last().is_some_and(|p| p.english) {
            return spans.get(english_before - 1).map(|span| span.1);
        }
        spans.get(english_before).map(|span| span.0)
    }
}

/// Python の `str.find(word, cursor)`（文字の番号）。
fn find_from(chars: &[char], word: &[char], cursor: usize) -> Option<usize> {
    if cursor + word.len() > chars.len() {
        return None;
    }
    (cursor..=chars.len() - word.len()).find(|&i| chars[i..i + word.len()] == *word)
}

/// 区切りの字を決める。両側が英単語の空白と、英単語の隣の "-" は残す（mark）。ほかの空白は落とす。
pub fn finalize_marks(run: &[char], pieces: &[Piece]) -> Vec<Piece> {
    let mut result = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        let before_english = index > 0 && pieces[index - 1].english;
        let after_english = pieces.get(index + 1).is_some_and(|p| p.english);
        if piece.mark {
            if before_english && after_english {
                result.push(piece.clone());
            }
        } else if piece.is_kana() && run[piece.start..piece.end] == [HYPHEN] && (before_english || after_english) {
            result.push(Piece::mark(piece.start, piece.end, HYPHEN.to_string()));
        } else {
            result.push(piece.clone());
        }
    }
    result
}

/// `run` を分ける方法（費用の小さい順）。
///
/// 表にない英単語は、それなしでは覆えないときだけ足す: extra_word の語と、読めない字のまわりの推測を一緒に。
/// 頭が大文字なら頭の英単語の候補をいつも足す。`fold_capital` が偽なら、頭の大文字を小文字として読む道を作らない
/// （大文字の語がくっついた語の並び）。extra_word は、はじめの分け方（extra_word を辺に使わない）でも、空白の向こうが
/// 英語の語を残す道の判断に使う（1回の呼び出しの中で語ごとに覚える）。`MAX_RUN_CHARS` より長い並びは `TooLong`。
pub fn segment(
    run: &[char],
    table: &EnglishTable,
    extra_word: ExtraWord,
    fold_capital: bool,
) -> Result<Vec<Segmentation>, SegmentError> {
    segment_forced(run, table, extra_word, fold_capital, None)
}

/// `segment` に、英語に固定する利用者の語（鍵 → 正しい表記。英字だけの語と2語以上の名前）を足したもの。
///
/// 並びの中の、空白で区切った語全体（2語以上なら語全体の並び）が鍵と同じ（大文字・小文字を問わない）ところは、
/// すべての道でその表記の英語に固定する（`forced_pieces`）。語の一部（honokana の hono）は固定しない。
/// `None` か空なら `segment` と同じ。
pub fn segment_forced(
    run: &[char],
    table: &EnglishTable,
    extra_word: ExtraWord,
    fold_capital: bool,
    forced: Option<&EnglishTable>,
) -> Result<Vec<Segmentation>, SegmentError> {
    if run.len() > MAX_RUN_CHARS {
        return Err(SegmentError::TooLong { chars: run.len() });
    }
    if run.is_empty() {
        return Ok(Vec::new());
    }
    let cache: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    let cached = |word: &str| -> Result<bool, ReadingError> {
        if let Some(&known) = cache.borrow().get(word) {
            return Ok(known);
        }
        let known = extra_word.map_or(Ok(false), |extra| extra(word))?;
        cache.borrow_mut().insert(word.to_string(), known);
        Ok(known)
    };
    let known: ExtraWord = extra_word.map(|_| &cached as &dyn Fn(&str) -> Result<bool, ReadingError>);
    let always = head_map(run);
    let pinned = forced.map(|forced| forced_pieces(run, forced)).unwrap_or_default();
    let options = SegmentOptions {
        known,
        fold_capital,
        forced: &pinned,
    };
    let found = segment_with(run, table, None, &always, options, true)?;
    if !found.is_empty() {
        return Ok(found);
    }
    // 読めない字があるときは、extra_word の語と推測を一緒に候補にする（resend を「れ＋send」だけにしない）
    let mut spans = guess_map(run);
    for (span, cost) in always.iter() {
        spans.insert(*span, *cost);
    }
    Ok(segment_with(run, table, known, &spans, options, false)?)
}

/// `segment_with` の、2回の呼び出しで同じもの。
#[derive(Clone, Copy)]
struct SegmentOptions<'a> {
    /// 空白の向こうが英語の語を英語で残す道に使う、英単語かを見る関数
    known: ExtraWord<'a>,
    fold_capital: bool,
    /// 固定する利用者の語の辺（始まり → 辺。`forced_pieces`）
    forced: &'a BTreeMap<usize, Piece>,
}

/// `require_ranked` なら、名前の辺を使わない道が1本もないとき空を返す。
fn segment_with(
    run: &[char],
    table: &EnglishTable,
    extra_word: ExtraWord,
    spans: &SpanMap,
    options: SegmentOptions,
    require_ranked: bool,
) -> Result<Vec<Segmentation>, ReadingError> {
    let names = &bundled_sections().multi_word_names;
    let lattice = Lattice::new(
        run,
        table,
        extra_word,
        spans,
        options.fold_capital,
        names,
        options.forced,
    )?;
    let ranked = lattice.paths(Mode::Ranked, MAX_SEGMENTATIONS);
    if require_ranked && ranked.is_empty() {
        return Ok(Vec::new());
    }
    let mut biased = Vec::new();
    for mode in [Mode::KanaFirst, Mode::EnglishFirst] {
        biased.extend(lattice.paths(mode, 1));
    }
    let base: Vec<Vec<Piece>> = ranked.iter().chain(&biased).cloned().collect();
    let named = name_path(&lattice, &base);
    let fixed: Vec<Vec<Piece>> = biased.iter().chain(&named).cloned().collect();
    let candidates = keep_known_words(&lattice, &base, options.known)?;
    let kept = choose_kept(run, &ranked, &fixed, candidates, named.len());
    let mut paths = trim_ranked(&ranked, &kept, named.len());
    paths.extend(kept.into_iter().map(|(variant, _)| variant));
    paths.extend(named);
    paths.extend(biased);
    Ok(collect_segmentations(run, table, &lattice, paths))
}

/// 道ごとにコマンドの形と区切りの字を決め、同じ読みは先のものを残して、費用の小さい順に並べる。
fn collect_segmentations(
    run: &[char],
    table: &EnglishTable,
    lattice: &Lattice,
    paths: Vec<Vec<Piece>>,
) -> Vec<Segmentation> {
    let table_spans = lattice.penalised_spans();
    let mut results: OrderedMap<String, Segmentation> = OrderedMap::new();
    for raw in paths {
        // 固定した利用者の語を、語ごとの英単語（name。コマンドの形で小文字にしない）に開く
        let raw = if lattice.has_forced() { open_names(&raw) } else { raw };
        let raw = typed_names_in_command_form(run, table, &raw);
        let pieces = finalize_marks(run, &raw);
        let reading = reading_of(&pieces);
        if pieces.is_empty() || results.contains_key(&reading) {
            continue;
        }
        let converted_table_words = converted_table_words(&pieces, &table_spans);
        let cost = lattice.path_cost(&raw);
        results.insert(
            reading,
            Segmentation {
                pieces,
                cost,
                converted_table_words,
            },
        );
    }
    let mut found = results.into_values();
    found.sort_by(|a, b| a.cost.partial_cmp(&b.cost).unwrap_or(Ordering::Equal));
    found
}

/// 罰の対象の表の語のうち、単位の切れ目に始まり・終わり、1字でも仮名にしたものの数（英単語として残していないもの）。
/// 英単語と仮名に切った語（cargo の car＋ゴ）も数える（2026-11-26）。英単語だけに切った語（car＋go を両方英語）は
/// 数えない。
fn converted_table_words(pieces: &[Piece], table_spans: &[(usize, usize)]) -> usize {
    let is_bound = |position: usize| pieces.iter().any(|p| p.start == position || p.end == position);
    let has_kana = |start: usize, end: usize| pieces.iter().any(|p| p.is_kana() && p.start < end && start < p.end);
    table_spans
        .iter()
        .filter(|&&(start, end)| is_bound(start) && is_bound(end) && has_kana(start, end))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_marks_fails_when_a_word_is_longer_than_the_output() {
        let seg = Segmentation {
            pieces: vec![
                Piece::new(0, 6, "GitHub", true),
                Piece::mark(6, 7, " "),
                Piece::new(7, 10, "API", true),
            ],
            cost: 0.0,
            converted_table_words: 0,
        };
        assert_eq!(seg.restore_marks("Git"), None);
        assert_eq!(seg.restore_marks("GitHubAPI").as_deref(), Some("GitHub API"));
    }
}
