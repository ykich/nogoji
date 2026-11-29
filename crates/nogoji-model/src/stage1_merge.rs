//! 段階1 の続き: 隣り合う2つか3つの漢字語を、まとめて再変換する。**Python に対応する処理はない（Rust だけ）**。
//!
//! 漢字2字の語を、同じ読みの別の漢字2字で書いてしまい、辞書にない並びになると、Sudachi は1字ずつの語に割る
//! （例: 「回義」→「回」（カイ）と「義」（ギ））。語ごとの確認では、片方だけ変えても辞書にない並びのままなので、
//! 文単位の余裕が負になり、直せない。2語をまとめ、読みをつないだもの（カイギ）で再変換すると直せる。
//! 3字の語を1字ずつ3つで書いたとき（例: 「冷蔵庫」→「例象個」）は、どの2つを直しても辞書にない並びが残るので、
//! 3語をまとめ、読みをつないだもの（レイゾウコ）で再変換する。
//!
//! まとめるのは表記が漢字だけの語（仮名を含む語はまとめない）。2語の組は少なくとも片方が1字、3語の並びは少なくとも
//! 2つが1字のもの。4語以上はまとめない。語ごとの確認が変えた語を含むものは確かめない。
//! 2語の組と3語の並びは、同じ選び方（余裕の大きい順・重なりと読みの確認）で取り合う。

use std::sync::atomic::AtomicBool;

use nogoji_core::{apply_edits, is_kanji, overlaps_any, Edit, Morpheme, Span};

use crate::error::ProofreadError;
use crate::stage1::{
    check_cancel, check_target, find_targets, select_edits, Analyzer, Candidate, KanaKanjiModel, TextContext,
    KANJI_SWAP_RULES,
};

/// 2語の組で、1字の語がいくつ要るか（少なくとも片方）
const MIN_SINGLES_IN_PAIR: usize = 1;
/// 3語の並びで、1字の語がいくつ要るか（少なくとも2つ）
const MIN_SINGLES_IN_TRIPLE: usize = 2;

/// まとめて確かめる2語の組と3語の並びを、1つの語（表記と読みをつないだもの）にして返す。
///
/// まとめるのは、`find_targets` が選ぶ語（漢字語・読みが片仮名・コードや URL の外など）のうち、
/// 表記が漢字だけで（仮名を含む語、例えば「任し」「新しい」は組まない）、間を空けずに隣り合う語。
/// 2語の組は少なくとも片方が1字、3語の並びは少なくとも2つが1字のもの（4語以上はまとめない）。
/// `changed`（語ごとの確認が変えた範囲）に重なるものは外す。
/// 並びは、2語の組（位置の順）の後に3語の並び（位置の順）。余裕が同じなら、選ぶときに2語の組が先になる。
/// まとめた語の品詞は各語の品詞を並べたもの（どれかが固有名詞なら、まとめた語も固有名詞として扱われる）。
pub(crate) fn merge_targets(text: &str, morphemes: &[Morpheme], changed: &[Span]) -> Vec<Morpheme> {
    let targets = find_targets(text, morphemes);
    let pairs = targets
        .windows(2)
        .filter(|words| is_mergeable(words, MIN_SINGLES_IN_PAIR));
    let triples = targets
        .windows(3)
        .filter(|words| is_mergeable(words, MIN_SINGLES_IN_TRIPLE));
    pairs
        .chain(triples)
        .map(merged)
        .filter(|word| !overlaps_any(Span::new(word.start, word.end), changed))
        .collect()
}

fn is_single_character(word: &Morpheme) -> bool {
    word.surface.chars().count() == 1
}

fn is_kanji_only(word: &Morpheme) -> bool {
    word.surface.chars().all(is_kanji)
}

/// 間を空けずに隣り合い、表記が漢字だけで、1字の語が `min_singles` 以上ある並びか。
fn is_mergeable(words: &[&Morpheme], min_singles: usize) -> bool {
    let adjacent = words.windows(2).all(|pair| pair[0].end == pair[1].start);
    let singles = words.iter().filter(|word| is_single_character(word)).count();
    adjacent && words.iter().all(|word| is_kanji_only(word)) && singles >= min_singles
}

/// 並んだ語をつないで1語にする（`words` は空でない）。
fn merged(words: &[&Morpheme]) -> Morpheme {
    Morpheme {
        surface: words.iter().map(|word| word.surface.as_str()).collect(),
        reading: words.iter().map(|word| word.reading.as_str()).collect(),
        start: words[0].start,
        end: words[words.len() - 1].end,
        pos: words.iter().flat_map(|word| word.pos.iter().cloned()).collect(),
    }
}

/// 置き換えと、採用に使った余裕（`select_edits` が返す形）。
pub(crate) type ScoredEdits = Vec<(Edit, f64)>;

fn span_of(edit: &Edit) -> Span {
    Span::new(edit.start, edit.end)
}

/// ほかの確認が変えた範囲: 残した置き換え `kept` と、先に決めた置き換え `locked` の範囲。
pub(crate) fn changed_spans(kept: &ScoredEdits, locked: &[Span]) -> Vec<Span> {
    kept.iter()
        .map(|(edit, _)| span_of(edit))
        .chain(locked.iter().copied())
        .collect()
}

/// 余裕の大きい順に並んだ、まとめた語の置き換え `merged`（2語の組と3語の並び）を1つずつ `kept` に足していき、
/// すでに残したものに重ならず、足しても文全体の読みが変わらないものだけを残す。
///
/// 重なりは読みを確かめながら見る（3語が続くと、2つの組と3語の並びが語を取り合う。余裕の大きいものが読みで外れたら、
/// 重なっていたほかのものを確かめる）。読みは、両方を `normalize` でそろえてから比べる。
pub(crate) fn add_preserving_reading<A: Analyzer>(
    analyzer: &A,
    context: &TextContext,
    kept: ScoredEdits,
    merged: ScoredEdits,
    normalize: fn(&str) -> String,
    locked: &[Span],
) -> Result<ScoredEdits, ProofreadError> {
    let original_reading = normalize(context.original_reading);
    let mut chosen = kept;
    for candidate in merged {
        // 先に決めた置き換え `locked` にも重ねない（対象を選ぶときにも外しているが、置き換えの範囲でも確かめる）
        let spans = changed_spans(&chosen, locked);
        if overlaps_any(span_of(&candidate.0), &spans) {
            continue;
        }
        let trial: Vec<Edit> = chosen
            .iter()
            .chain(std::iter::once(&candidate))
            .map(|(e, _)| e.clone())
            .collect();
        if normalize(&analyzer.reading(&apply_edits(context.text, &trial)?)?) == original_reading {
            chosen.push(candidate);
        }
    }
    Ok(chosen)
}

/// 語ごとの確認で残した置き換え `kept` に、2語か3語をまとめて確かめた置き換えを足す（Python に対応する処理はない）。
///
/// 採用の決まりは語ごとの確認と同じ（語単位と文単位の余裕の小さいほうが `threshold` 以上・文全体の読みが変わらない・
/// 固有名詞を含まない）。足した後も文全体の読みが変わらないものだけを残す。返す2つ目は、まとめた語の記録
/// （2語の組を位置の順に並べた後に、3語の並びを位置の順に並べる）。`locked`（先に決めた置き換え）に重なるものも確かめない。
pub(crate) fn add_merged_edits<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    threshold: f64,
    cancel: &AtomicBool,
    kept: ScoredEdits,
    locked: &[Span],
) -> Result<(ScoredEdits, Vec<Candidate>), ProofreadError> {
    let changed = changed_spans(&kept, locked);
    let mut candidates = Vec::new();
    for word in merge_targets(context.text, context.morphemes, &changed) {
        check_cancel(cancel)?;
        let record = check_target(model, analyzer, context, &word, threshold)?;
        candidates.push(record);
    }
    let merged = select_edits(&candidates, threshold);
    let all = add_preserving_reading(analyzer, context, kept, merged, KANJI_SWAP_RULES.normalize, locked)?;
    Ok((all, candidates))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表記と読みの並びから、続けて並んだ形態素を作る（品詞は普通名詞）。
    fn morphemes(words: &[(&str, &str)]) -> Vec<Morpheme> {
        let mut start = 0;
        words
            .iter()
            .map(|(surface, reading)| {
                let end = start + surface.chars().count();
                let morpheme = Morpheme {
                    surface: surface.to_string(),
                    reading: reading.to_string(),
                    start,
                    end,
                    pos: vec!["名詞".to_string(), "普通名詞".to_string()],
                };
                start = end;
                morpheme
            })
            .collect()
    }

    fn text_of(morphemes: &[Morpheme]) -> String {
        morphemes.iter().map(|m| m.surface.as_str()).collect()
    }

    fn surfaces(merged: &[Morpheme]) -> Vec<(&str, &str, usize, usize)> {
        merged
            .iter()
            .map(|m| (m.surface.as_str(), m.reading.as_str(), m.start, m.end))
            .collect()
    }

    #[test]
    fn two_adjacent_kanji_words_with_a_single_character_one_are_merged() {
        let words = morphemes(&[
            ("来週", "ライシュウ"),
            ("の", "ノ"),
            ("回", "カイ"),
            ("義", "ギ"),
            ("に", "ニ"),
        ]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(surfaces(&merged), vec![("回義", "カイギ", 3, 5)]);
    }

    #[test]
    fn a_single_character_word_next_to_a_longer_one_is_merged() {
        let words = morphemes(&[("機", "キ"), ("能力", "ノウリョク"), ("を", "ヲ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(surfaces(&merged), vec![("機能力", "キノウリョク", 0, 3)]);
    }

    #[test]
    fn a_word_with_kana_in_its_surface_is_not_merged() {
        // 動詞の語幹（任し）や形容詞（新しい）と組むと、読みをつないだ再変換が別の語の並びを作る
        let verb = morphemes(&[("確", "カク"), ("任し", "マカシ"), ("た", "タ")]);
        assert!(merge_targets(&text_of(&verb), &verb, &[]).is_empty());
        let adjective = morphemes(&[("新しい", "アタラシイ"), ("機", "キ"), ("を", "ヲ")]);
        assert!(merge_targets(&text_of(&adjective), &adjective, &[]).is_empty());
    }

    #[test]
    fn two_words_of_two_or_more_characters_are_not_merged() {
        let words = morphemes(&[("会議", "カイギ"), ("資料", "シリョウ"), ("を", "ヲ")]);
        assert!(merge_targets(&text_of(&words), &words, &[]).is_empty());
    }

    #[test]
    fn words_with_something_between_them_are_not_merged() {
        let words = morphemes(&[("回", "カイ"), ("の", "ノ"), ("義", "ギ")]);
        assert!(merge_targets(&text_of(&words), &words, &[]).is_empty());
    }

    #[test]
    fn a_gap_in_positions_is_not_adjacent() {
        // 空白などで位置が空いている（形態素の並びでは隣でも、文の上では隣り合わない）
        let mut words = morphemes(&[("回", "カイ"), ("義", "ギ")]);
        words[1].start += 1;
        words[1].end += 1;
        assert!(merge_targets("回 義", &words, &[]).is_empty());
    }

    #[test]
    fn non_kanji_words_and_words_without_a_katakana_reading_are_not_merged() {
        let kana = morphemes(&[("回", "カイ"), ("ぎ", "ギ")]);
        assert!(merge_targets(&text_of(&kana), &kana, &[]).is_empty());
        let no_reading = morphemes(&[("回", "カイ"), ("義", "")]);
        assert!(merge_targets(&text_of(&no_reading), &no_reading, &[]).is_empty());
    }

    #[test]
    fn a_pair_containing_a_word_already_changed_is_not_merged() {
        let words = morphemes(&[("回", "カイ"), ("義", "ギ")]);
        assert!(merge_targets(&text_of(&words), &words, &[Span::new(1, 2)]).is_empty());
        assert!(merge_targets(&text_of(&words), &words, &[Span::new(0, 1)]).is_empty());
        // 離れた所の変更は関係ない
        assert_eq!(merge_targets(&text_of(&words), &words, &[Span::new(2, 3)]).len(), 1);
    }

    #[test]
    fn three_single_character_words_give_two_overlapping_pairs_and_a_triple() {
        // 組を先に（位置の順）、3語を後に並べる
        let words = morphemes(&[("樹", "ジュ"), ("宇", "ウ"), ("文", "ブン"), ("だ", "ダ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(
            surfaces(&merged),
            vec![
                ("樹宇", "ジュウ", 0, 2),
                ("宇文", "ウブン", 1, 3),
                ("樹宇文", "ジュウブン", 0, 3)
            ]
        );
    }

    #[test]
    fn three_words_with_two_single_character_ones_are_merged() {
        let words = morphemes(&[("回", "カイ"), ("義", "ギ"), ("資料", "シリョウ"), ("を", "ヲ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(
            surfaces(&merged),
            vec![
                ("回義", "カイギ", 0, 2),
                ("義資料", "ギシリョウ", 1, 4),
                ("回義資料", "カイギシリョウ", 0, 4)
            ]
        );
        let middle = morphemes(&[("回", "カイ"), ("会議", "カイギ"), ("室", "シツ")]);
        let merged = merge_targets(&text_of(&middle), &middle, &[]);
        assert_eq!(merged.last().map(|m| m.surface.as_str()), Some("回会議室"));
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn three_words_with_only_one_single_character_one_are_not_merged() {
        let words = morphemes(&[("機", "キ"), ("能力", "ノウリョク"), ("会議", "カイギ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(surfaces(&merged), vec![("機能力", "キノウリョク", 0, 3)]);
    }

    #[test]
    fn four_single_character_words_give_pairs_and_triples_but_never_four() {
        let words = morphemes(&[("回", "カイ"), ("義", "ギ"), ("室", "シツ"), ("用", "ヨウ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        let spans: Vec<(usize, usize)> = merged.iter().map(|m| (m.start, m.end)).collect();
        assert_eq!(spans, vec![(0, 2), (1, 3), (2, 4), (0, 3), (1, 4)]);
    }

    #[test]
    fn three_words_are_not_merged_across_a_gap_or_a_kana_word() {
        // 3語目の前に空白（位置が空く）
        let mut gap = morphemes(&[("回", "カイ"), ("義", "ギ"), ("室", "シツ")]);
        gap[2].start += 1;
        gap[2].end += 1;
        assert_eq!(
            surfaces(&merge_targets("回義 室", &gap, &[])),
            vec![("回義", "カイギ", 0, 2)]
        );
        // 間に助詞
        let particle = morphemes(&[("回", "カイ"), ("の", "ノ"), ("義", "ギ"), ("室", "シツ")]);
        assert_eq!(
            surfaces(&merge_targets(&text_of(&particle), &particle, &[])),
            vec![("義室", "ギシツ", 2, 4)]
        );
        // 仮名を含む語とは組まない
        let verb = morphemes(&[("回", "カイ"), ("義", "ギ"), ("任し", "マカシ"), ("た", "タ")]);
        assert_eq!(
            surfaces(&merge_targets(&text_of(&verb), &verb, &[])),
            vec![("回義", "カイギ", 0, 2)]
        );
    }

    #[test]
    fn a_triple_containing_a_word_already_changed_is_not_merged() {
        let words = morphemes(&[("回", "カイ"), ("義", "ギ"), ("室", "シツ")]);
        let merged = merge_targets(&text_of(&words), &words, &[Span::new(2, 3)]);
        assert_eq!(surfaces(&merged), vec![("回義", "カイギ", 0, 2)]);
    }

    #[test]
    fn the_merged_triple_is_a_proper_noun_when_any_word_is() {
        let mut words = morphemes(&[("樹", "ジュ"), ("宇", "ウ"), ("文", "ブン")]);
        words[2].pos = vec!["名詞".to_string(), "固有名詞".to_string()];
        let merged = merge_targets(&text_of(&words), &words, &[]);
        let triple = merged.iter().find(|m| m.surface == "樹宇文").expect("3語");
        assert!(triple.is_proper_noun());
    }

    #[test]
    fn the_merged_word_is_a_proper_noun_when_either_word_is() {
        let mut words = morphemes(&[("回", "カイ"), ("義", "ギ")]);
        words[1].pos = vec!["名詞".to_string(), "固有名詞".to_string()];
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert!(merged[0].is_proper_noun());
        let plain = morphemes(&[("回", "カイ"), ("義", "ギ")]);
        assert!(!merge_targets(&text_of(&plain), &plain, &[])[0].is_proper_noun());
    }

    #[test]
    fn words_inside_code_are_not_merged() {
        // `回義` はコードの中（protected）
        let words = vec![
            Morpheme {
                surface: "`".into(),
                reading: "`".into(),
                start: 0,
                end: 1,
                pos: vec![],
            },
            Morpheme {
                surface: "回".into(),
                reading: "カイ".into(),
                start: 1,
                end: 2,
                pos: vec![],
            },
            Morpheme {
                surface: "義".into(),
                reading: "ギ".into(),
                start: 2,
                end: 3,
                pos: vec![],
            },
            Morpheme {
                surface: "`".into(),
                reading: "`".into(),
                start: 3,
                end: 4,
                pos: vec![],
            },
        ];
        assert!(merge_targets("`回義`", &words, &[]).is_empty());
    }
}
