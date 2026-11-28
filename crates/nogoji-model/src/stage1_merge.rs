//! 段階1 の続き: 隣り合う2つの漢字語を、まとめて再変換する。**Python に対応する処理はない（Rust だけ）**。
//!
//! 漢字2字の語を、同じ読みの別の漢字2字で書いてしまい、辞書にない並びになると、Sudachi は1字ずつの語に割る
//! （例: 「回義」→「回」（カイ）と「義」（ギ））。語ごとの確認では、片方だけ変えても辞書にない並びのままなので、
//! 文単位の余裕が負になり、直せない。2語をまとめ、読みをつないだもの（カイギ）で再変換すると直せる。
//!
//! まとめるのは表記が漢字だけの2語だけ（3語以上・仮名を含む語はまとめない）。語ごとの確認が変えた語を含む組は確かめない。

use std::sync::atomic::AtomicBool;

use nogoji_core::{apply_edits, is_kanji, overlaps_any, Edit, Morpheme, Span};

use crate::error::ProofreadError;
use crate::stage1::{
    check_cancel, check_target, find_targets, select_edits, Analyzer, Candidate, KanaKanjiModel, TextContext,
};

/// まとめて確かめる2語の組を、1つの語（表記と読みをつないだもの）にして返す。
///
/// 組にするのは、`find_targets` が選ぶ語（漢字語・読みが片仮名・コードや URL の外など）のうち、
/// 表記が漢字だけで（仮名を含む語、例えば「任し」「新しい」は組まない）、間を空けずに隣り合い、
/// 少なくとも片方が1字の2語。`changed`（語ごとの確認が変えた範囲）に重なる組は外す。
/// まとめた語の品詞は2語の品詞を並べたもの（どちらかが固有名詞なら、まとめた語も固有名詞として扱われる）。
pub(crate) fn merge_targets(text: &str, morphemes: &[Morpheme], changed: &[Span]) -> Vec<Morpheme> {
    let targets = find_targets(text, morphemes);
    targets
        .windows(2)
        .filter(|pair| is_mergeable(pair[0], pair[1]))
        .map(|pair| merged(pair[0], pair[1]))
        .filter(|word| !overlaps_any(Span::new(word.start, word.end), changed))
        .collect()
}

fn is_single_character(word: &Morpheme) -> bool {
    word.surface.chars().count() == 1
}

fn is_kanji_only(word: &Morpheme) -> bool {
    word.surface.chars().all(is_kanji)
}

fn is_mergeable(first: &Morpheme, second: &Morpheme) -> bool {
    first.end == second.start
        && is_kanji_only(first)
        && is_kanji_only(second)
        && (is_single_character(first) || is_single_character(second))
}

fn merged(first: &Morpheme, second: &Morpheme) -> Morpheme {
    Morpheme {
        surface: format!("{}{}", first.surface, second.surface),
        reading: format!("{}{}", first.reading, second.reading),
        start: first.start,
        end: second.end,
        pos: first.pos.iter().chain(&second.pos).cloned().collect(),
    }
}

/// 置き換えと、採用に使った余裕（`select_edits` が返す形）。
type ScoredEdits = Vec<(Edit, f64)>;

fn span_of(edit: &Edit) -> Span {
    Span::new(edit.start, edit.end)
}

/// 余裕の大きい順に並んだ組の置き換え `merged` を1つずつ `kept` に足していき、すでに残したものに重ならず、
/// 足しても文全体の読みが変わらないものだけを残す。
///
/// 重なりは読みを確かめながら見る（3語が続くと、2つの組が1語を取り合う。余裕の大きい組が読みで外れたら、
/// 重なっていたもう一方の組を確かめる）。
fn add_preserving_reading<A: Analyzer>(
    analyzer: &A,
    context: &TextContext,
    kept: ScoredEdits,
    merged: ScoredEdits,
) -> Result<ScoredEdits, ProofreadError> {
    let mut chosen = kept;
    for candidate in merged {
        let spans: Vec<Span> = chosen.iter().map(|(edit, _)| span_of(edit)).collect();
        if overlaps_any(span_of(&candidate.0), &spans) {
            continue;
        }
        let trial: Vec<Edit> = chosen
            .iter()
            .chain(std::iter::once(&candidate))
            .map(|(e, _)| e.clone())
            .collect();
        if analyzer.reading(&apply_edits(context.text, &trial)?)? == context.original_reading {
            chosen.push(candidate);
        }
    }
    Ok(chosen)
}

/// 語ごとの確認で残した置き換え `kept` に、2語をまとめて確かめた置き換えを足す（Python に対応する処理はない）。
///
/// 採用の決まりは語ごとの確認と同じ（語単位と文単位の余裕の小さいほうが `threshold` 以上・文全体の読みが変わらない・
/// 固有名詞を含まない）。足した後も文全体の読みが変わらないものだけを残す。返す2つ目は、まとめた組の記録。
pub(crate) fn add_merged_edits<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    threshold: f64,
    cancel: &AtomicBool,
    kept: ScoredEdits,
) -> Result<(ScoredEdits, Vec<Candidate>), ProofreadError> {
    let changed: Vec<Span> = kept.iter().map(|(edit, _)| Span::new(edit.start, edit.end)).collect();
    let mut candidates = Vec::new();
    for word in merge_targets(context.text, context.morphemes, &changed) {
        check_cancel(cancel)?;
        let record = check_target(model, analyzer, context, &word, threshold)?;
        candidates.push(record);
    }
    let merged = select_edits(&candidates, threshold);
    let all = add_preserving_reading(analyzer, context, kept, merged)?;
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
    fn three_single_character_words_give_two_overlapping_pairs_and_never_a_triple() {
        let words = morphemes(&[("回", "カイ"), ("義", "ギ"), ("室", "シツ")]);
        let merged = merge_targets(&text_of(&words), &words, &[]);
        assert_eq!(
            surfaces(&merged),
            vec![("回義", "カイギ", 0, 2), ("義室", "ギシツ", 1, 3)]
        );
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
