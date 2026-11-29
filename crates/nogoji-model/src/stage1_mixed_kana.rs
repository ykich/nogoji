//! 段階1 の続き: 入力の途中で平仮名から片仮名に切り替わったまま、変換されずに残った語を直す。
//! **Python に対応する処理はない（Rust だけ）**。
//!
//! 「説明」を打つ途中で片仮名に切り替わると「せつメイ」と残る。Sudachi は「せつ」と辞書にない「メイ」のように割り、
//! 語ごとの確認（`stage1::find_targets`）は漢字語しか見ないので直せない。平仮名のすぐ後に片仮名が続く所で、
//! 片仮名の並びに平仮名を 1〜`MAX_PREFIX_CHARS` 字付けた並びを1語とみなし、読み（平仮名を片仮名にしたもの）から
//! zenz で変換し直す。採用の決まりは語ごとの確認と同じ（`check_target_with`・`select_edits`）で、違いは次の3つ。
//! - 候補は漢字を含む漢字と平仮名だけの出力（`is_conversion_of`）。片仮名の部分を平仮名にしただけで終わる出力、
//!   前に付けた平仮名を頭にそのまま残す出力（おカネ → お金）、語が切り替わりをまたがない出力
//!   （`straddles_switch`。例: いえのカギ → 家の｜鍵）は取らない（片仮名だけで書いた語を漢字にしただけになるため）
//! - 文全体の読みは、平仮名を片仮名にそろえて比べる（辞書にない語の読みは表記のままのため）
//! - 固有名詞かどうかは、置き換えた後の語で見る（Sudachi は辞書にない片仮名を固有名詞として返すことがあるため）
//!
//! 片仮名の部分が辞書にある語かどうかでは外さない（「ン」「シャ」「カン」など、打ち間違いの片仮名の多くが辞書にある）。
//! 外来語・人名（メモ・スマホなど）は、zenz が打ったままの表記を高い確率で出すので、余裕が閾値に届かない。
//! そう分かった切り替わりは、前に付ける平仮名の長い並びを確かめない（zenz を呼ぶ回数を減らす）。

use std::sync::atomic::AtomicBool;

use nogoji_core::{apply_edits, overlaps_any, protected_spans, Edit, Morpheme, Span};

use crate::error::ProofreadError;
use crate::stage1::{
    check_cancel, check_target_with, select_edits, Analyzer, Candidate, KanaKanjiModel, SwapRules, TextContext,
};
use crate::stage1_merge::{add_preserving_reading, changed_spans, ScoredEdits};
use crate::zenz_text::{
    is_hiragana, is_kanji_word, is_katakana, sentence_span, stray_latin_spans, to_katakana, touches_any,
};

/// 片仮名の前に付ける平仮名の、いちばん長いもの（字数）
const MAX_PREFIX_CHARS: usize = 5;
/// 長音記号。片仮名の並びの途中・末尾には含めるが、平仮名のすぐ後の「ー」は切り替わりとみなさない（例: すごーい）
const LONG_VOWEL_MARK: char = 'ー';
/// 語の頭にならない平仮名（小さい仮名・ん・っ）。前に付ける平仮名は、ここからは始めない
const NOT_WORD_INITIAL: [char; 13] = [
    'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'ゃ', 'ゅ', 'ょ', 'ゎ', 'ゕ', 'ゖ', 'ん', 'っ',
];
/// 片仮名の語の前に付けて、わざと片仮名で書く書き方になる接頭辞（例: おススメ）
const HONORIFIC_PREFIXES: [&str; 2] = ["お", "ご"];
/// 擬音語・擬態語とみなす、くり返す並びの最小の字数（1字のくり返し「ササ」は普通の語にもある）
const MIN_REPEATED_CHARS: usize = 2;
/// 平仮名に戻せる片仮名の範囲（ァ〜ヶ。ヴは ゔ、ヵヶ は ゕゖ になる）
const KATAKANA_LETTERS: (char, char) = ('ァ', 'ヶ');
const HIRAGANA_TO_KATAKANA_OFFSET: u32 = 0x60;
/// Sudachi の品詞の大分類で、接頭辞
const PREFIX_POS: &str = "接頭辞";

/// 平仮名のすぐ後に片仮名が続く所（切り替わり）。`kana` は片仮名の並び、`hiragana_start` はその前の平仮名の並びの始まり。
struct Switch {
    hiragana_start: usize,
    kana: Span,
}

/// 文の中の切り替わりを、位置の順に返す。片仮名の並びは「ー」を含めて続くかぎり取る。
fn switches(chars: &[char]) -> Vec<Switch> {
    let mut found = Vec::new();
    for start in 1..chars.len() {
        let begins = is_hiragana(chars[start - 1]) && is_katakana(chars[start]) && chars[start] != LONG_VOWEL_MARK;
        if !begins {
            continue;
        }
        let end = (start..chars.len())
            .find(|&i| !is_katakana(chars[i]))
            .unwrap_or(chars.len());
        let hiragana_start = (0..start).rev().find(|&i| !is_hiragana(chars[i])).map_or(0, |i| i + 1);
        found.push(Switch {
            hiragana_start,
            kana: Span::new(start, end),
        });
    }
    found
}

/// 1つの切り替わりの、平仮名を前に 1〜`MAX_PREFIX_CHARS` 字付けた並び（短い順）。
fn prefixed(chars: &[char], switch: &Switch) -> Vec<Morpheme> {
    let longest = (switch.kana.start - switch.hiragana_start).min(MAX_PREFIX_CHARS);
    (1..=longest)
        .filter(|length| !NOT_WORD_INITIAL.contains(&chars[switch.kana.start - length]))
        .map(|length| {
            let start = switch.kana.start - length;
            let surface: String = chars[start..switch.kana.end].iter().collect();
            Morpheme {
                reading: to_katakana(&surface),
                surface,
                start,
                end: switch.kana.end,
                pos: Vec::new(),
            }
        })
        .collect()
}

/// 片仮名を平仮名にする（長音記号などはそのまま）。
fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if KATAKANA_LETTERS.0 <= ch && ch <= KATAKANA_LETTERS.1 {
                char::from_u32(u32::from(ch) - HIRAGANA_TO_KATAKANA_OFFSET).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// 混ざった並びの末尾の片仮名（切り替わりの後の片仮名の並び）。
fn trailing_katakana(run: &str) -> String {
    let chars: Vec<char> = run.chars().collect();
    let start = (0..chars.len())
        .rev()
        .find(|&i| !is_katakana(chars[i]))
        .map_or(0, |i| i + 1);
    chars[start..].iter().collect()
}

/// 変換し直した出力として取れるか。漢字語（漢字を1字以上含み、漢字と平仮名だけ）で、元の並びと違い、
/// 次のどちらでもないもの。
/// - 片仮名の部分を平仮名にしただけで終わる（わざと片仮名にした文末の助詞など。例: かわいいネ → 可愛いね）
/// - 前に付けた平仮名を、頭にそのまま残す（片仮名だけを漢字にした。例: おカネ → お金）。切り替わりの打ち間違いなら、
///   前の平仮名も変換した語の一部になる（例: せつメイ → 説明）
fn is_conversion_of(original: &str, output: &str) -> bool {
    let katakana = trailing_katakana(original);
    let prefix = &original[..original.len() - katakana.len()];
    output != original
        && is_kanji_word(output)
        && !output.ends_with(&to_hiragana(&katakana))
        && !output.starts_with(prefix)
}

/// モデルが挙げた候補から、取れる出力（`is_conversion_of`）のうち最も確率の高いものを選ぶ。
/// 返すのは (候補, 余裕)。同点なら先に出てきたほう（`best_swap` と同じ）。
fn best_kanji_conversion(original: &str, original_logprob: f64, hypotheses: &[(String, f64)]) -> Option<(String, f64)> {
    let mut best: Option<&(String, f64)> = None;
    for hypothesis in hypotheses.iter().filter(|(text, _)| is_conversion_of(original, text)) {
        if best.map_or(true, |(_, score)| hypothesis.1 > *score) {
            best = Some(hypothesis);
        }
    }
    best.map(|(text, score)| (text.clone(), score - original_logprob))
}

/// 文全体の読みは、平仮名を片仮名にそろえてから比べる。辞書にない語（混ざった並びの一部など）の読みは
/// 表記のままなので、平仮名の部分がそのまま残るため。
fn folded_reading(reading: &str) -> String {
    to_katakana(reading)
}

/// この確認の決まり: 漢字を含む語への変換（`best_kanji_conversion`）と、平仮名を片仮名にそろえた読みの比較
const MIXED_KANA_RULES: SwapRules = SwapRules {
    pick: best_kanji_conversion,
    normalize: folded_reading,
};

/// 出力 `output` の語が、切り替わりの位置（読みで、並び `run` の前に付けた平仮名の字数の後）をまたぐか。
///
/// 出力だけを形態素に分け（分割単位 C）、各語の読み（平仮名を片仮名にそろえる）の字数を足していって確かめる。
/// 分かれ目が切り替わりにあるなら、片仮名の部分は前とは別の語で、漢字にしたのは片仮名だけで書いた語
/// （例: いえのカギ → 家の｜鍵）。切り替わりの打ち間違いなら、漢字の語が切り替わりをまたぐ（例: せつメイ → 説明）。
/// 読みの字数の合計が並びの読みと合わない（辞書の読みが違う・読みがない語がある）ときは、位置を合わせられないので偽。
///
/// 分割単位 A（短い単位）では分けない。dev の打ち間違い 80 件の正解のうち 6 件（例: 郵便｜局）が、
/// 短い単位では切り替わりの位置で分かれ、正しい直しを捨てるため（分割単位 C では 0 件）。
fn straddles_switch<A: Analyzer>(analyzer: &A, run: &str, output: &str) -> Result<bool, ProofreadError> {
    let total = run.chars().count();
    let prefix_chars = total - trailing_katakana(run).chars().count();
    let mut read = 0;
    for morpheme in analyzer.tokenize(output)? {
        let reading = if morpheme.reading.is_empty() {
            &morpheme.surface
        } else {
            &morpheme.reading
        };
        read += folded_reading(reading).chars().count();
        if read == prefix_chars {
            return Ok(false);
        }
    }
    Ok(read == total)
}

/// 置き換えた後の文で、置き換えた語に重なる形態素に固有名詞があるか。
///
/// 形態素に分けるのは、置き換えた語を含む文（`sentence_span`）だけ（長い文章でも、全体を分け直さない）。
/// 語が文の境界をまたぐときは、文章全体を分ける。
fn introduces_proper_noun<A: Analyzer>(
    analyzer: &A,
    chars: &[char],
    target: &Morpheme,
    alternative: &str,
) -> Result<bool, ProofreadError> {
    let sentence = sentence_span(chars, target.start)
        .filter(|span| target.end <= span.end)
        .unwrap_or(Span::new(0, chars.len()));
    let text: String = chars[sentence.start..sentence.end].iter().collect();
    let start = target.start - sentence.start;
    let replaced = apply_edits(&text, &[Edit::new(start, target.end - sentence.start, alternative)])?;
    let span = Span::new(start, start + alternative.chars().count());
    Ok(analyzer
        .tokenize(&replaced)?
        .iter()
        .any(|m| m.is_proper_noun() && m.start < span.end && span.start < m.end))
}

/// 混ざった並び1つを変換し直し、記録を返す（`proper_noun` は置き換えた後の語で見る）。
fn check_mixed_run<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    target: &Morpheme,
    threshold: f64,
) -> Result<Candidate, ProofreadError> {
    // 安い確かめ（`is_conversion_of`）を先にし、通った出力だけを形態素に分ける
    let run = target.surface.as_str();
    let keep = |output: &str| Ok(is_conversion_of(run, output) && straddles_switch(analyzer, run, output)?);
    let mut record = check_target_with(model, analyzer, context, target, threshold, MIXED_KANA_RULES, &keep)?;
    record.proper_noun = match record.alternative.as_deref() {
        Some(alternative) => introduces_proper_noun(analyzer, context.chars, target, alternative)?,
        None => false,
    };
    Ok(record)
}

/// 段階1 のほかの確認で残した置き換え `kept` に、混ざった並びを変換し直した置き換えを足す（Python に対応する処理はない）。
///
/// 採用の決まりは語ごとの確認と同じ（語単位と文単位の余裕の小さいほうが `threshold` 以上・文全体の読みが変わらない・
/// 固有名詞を足さない）。ただし、候補は漢字語どうしの入れ替えでなく、漢字を含む語への変換で、読みは平仮名を片仮名に
/// そろえて比べる。1つの切り替わりの、前に付ける平仮名の長さの違う並びは重なるので、余裕のいちばん大きいものだけが残る。
/// `locked`（先に決めた置き換え）に重なる並びも確かめない。
pub(crate) fn add_mixed_kana_edits<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    threshold: f64,
    cancel: &AtomicBool,
    kept: ScoredEdits,
    locked: &[Span],
) -> Result<(ScoredEdits, Vec<Candidate>), ProofreadError> {
    let changed = changed_spans(&kept, locked);
    let mut candidates: Vec<Candidate> = Vec::new();
    // 並びは切り替わりごとに、前に付ける平仮名の短い順。打ったままの表記が自然（余裕が閾値に届きえない）と分かった
    // 切り替わりの、残りの長い並びは確かめない（外来語など。zenz を呼ぶ回数を減らす）
    let mut natural_switch_end: Option<usize> = None;
    for target in mixed_kana_targets(analyzer, context.text, context.morphemes, &changed)? {
        if natural_switch_end == Some(target.end) {
            continue;
        }
        check_cancel(cancel)?;
        let record = check_mixed_run(model, analyzer, context, &target, threshold)?;
        if record.original_logprob.is_some_and(|logprob| -logprob < threshold) {
            natural_switch_end = Some(target.end);
        }
        candidates.push(record);
    }
    let chosen = select_edits(&candidates, threshold);
    let all = add_preserving_reading(analyzer, context, kept, chosen, MIXED_KANA_RULES.normalize, locked)?;
    Ok((all, candidates))
}

/// 擬音語・擬態語の形か: 同じ2字以上の並びを2回くり返す（例: ドキドキ、ピカーピカー）。
fn is_repeated_sound(kana: &str) -> bool {
    let chars: Vec<char> = kana.chars().collect();
    let half = chars.len() / 2;
    chars.len() % 2 == 0 && half >= MIN_REPEATED_CHARS && chars[..half] == chars[half..]
}

/// 辞書に、表記がちょうど `surface` の語があるか。
fn is_dictionary_word<A: Analyzer>(analyzer: &A, surface: &str) -> Result<bool, ProofreadError> {
    Ok(analyzer
        .dictionary_entries(surface)?
        .iter()
        .any(|(found, _)| found == surface))
}

/// 混ざった並びのどれかが、そのまま辞書にある（決まった書き方）か。
fn is_any_dictionary_word<A: Analyzer>(analyzer: &A, runs: &[Morpheme]) -> Result<bool, ProofreadError> {
    for run in runs {
        if is_dictionary_word(analyzer, &run.surface)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// わざと片仮名で書く書き方か: 接頭辞の「お」「ご」のすぐ後に、辞書にある片仮名の語（例: おススメ）。
fn is_honorific_katakana<A: Analyzer>(
    analyzer: &A,
    morphemes: &[Morpheme],
    kana: &str,
    switch: &Switch,
) -> Result<bool, ProofreadError> {
    let honorific = morphemes.iter().any(|m| {
        m.end == switch.kana.start
            && HONORIFIC_PREFIXES.contains(&m.surface.as_str())
            && m.pos.first().map(String::as_str) == Some(PREFIX_POS)
    });
    Ok(honorific && is_dictionary_word(analyzer, kana)?)
}

/// 確かめる語の候補（混ざった並び）を、切り替わりの位置の順・前に付ける平仮名の短い順に返す。
///
/// 外すもの: 擬音語・擬態語の形の片仮名、接頭辞の「お」「ご」＋辞書にある片仮名の語、並びのどれかがそのまま辞書にある切り替わり。
/// コード・URL に重なる並び、ローマ字の打ち間違いの跡に接する並び、`changed`（ほかの確認が変えた範囲）に重なる並び。
/// 辞書は `Analyzer::dictionary_entries` で引く（既定の実装は辞書を引かないので、辞書による除外は効かない）。
pub(crate) fn mixed_kana_targets<A: Analyzer>(
    analyzer: &A,
    text: &str,
    morphemes: &[Morpheme],
    changed: &[Span],
) -> Result<Vec<Morpheme>, ProofreadError> {
    let chars: Vec<char> = text.chars().collect();
    let protected = protected_spans(text);
    let stray = stray_latin_spans(&chars);
    let mut targets = Vec::new();
    for switch in switches(&chars) {
        let kana: String = chars[switch.kana.start..switch.kana.end].iter().collect();
        if is_repeated_sound(&kana) || is_honorific_katakana(analyzer, morphemes, &kana, &switch)? {
            continue;
        }
        let runs = prefixed(&chars, &switch);
        if is_any_dictionary_word(analyzer, &runs)? {
            continue;
        }
        targets.extend(runs.into_iter().filter(|target| {
            let span = Span::new(target.start, target.end);
            !overlaps_any(span, &protected) && !touches_any(span, &stray) && !overlaps_any(span, changed)
        }));
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use nogoji_core::ReadingError;

    use super::*;

    /// 辞書を引くだけの偽の解析器（`dictionary_entries` だけを使う）。
    struct Dictionary(Vec<&'static str>);

    impl Analyzer for Dictionary {
        /// この偽の解析器に、辞書にない語はない。
        fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
            Ok(self.tokenize(text)?.into_iter().map(|m| (m, false)).collect())
        }

        fn tokenize(&self, _text: &str) -> Result<Vec<Morpheme>, ReadingError> {
            Ok(Vec::new())
        }

        fn reading(&self, text: &str) -> Result<String, ReadingError> {
            Ok(text.to_string())
        }

        fn dictionary_entries(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
            Ok(self
                .0
                .iter()
                .filter(|word| **word == surface)
                .map(|word| (word.to_string(), word.to_string()))
                .collect())
        }
    }

    /// 表記と品詞の並びから、続けて並んだ形態素を作る（読みは表記を片仮名にしたもの）。
    fn morphemes(words: &[(&str, &str)]) -> Vec<Morpheme> {
        let mut start = 0;
        words
            .iter()
            .map(|(surface, pos)| {
                let end = start + surface.chars().count();
                let morpheme = Morpheme {
                    surface: surface.to_string(),
                    reading: crate::zenz_text::to_katakana(surface),
                    start,
                    end,
                    pos: pos.split(',').map(str::to_string).collect(),
                };
                start = end;
                morpheme
            })
            .collect()
    }

    fn text_of(morphemes: &[Morpheme]) -> String {
        morphemes.iter().map(|m| m.surface.as_str()).collect()
    }

    fn found(dictionary: &[&'static str], words: &[(&str, &str)]) -> Vec<(String, String, usize, usize)> {
        let words = morphemes(words);
        mixed_kana_targets(&Dictionary(dictionary.to_vec()), &text_of(&words), &words, &[])
            .expect("候補")
            .into_iter()
            .map(|m| (m.surface, m.reading, m.start, m.end))
            .collect()
    }

    fn target(surface: &str, start: usize, end: usize) -> (String, String, usize, usize) {
        (surface.to_string(), crate::zenz_text::to_katakana(surface), start, end)
    }

    #[test]
    fn a_hiragana_prefix_followed_by_unknown_katakana_gives_one_target_per_prefix_length() {
        // 「説明」を打つ途中で片仮名に切り替わった（せつ＋メイ）。平仮名の並びは「はせつ」の3字
        let targets = found(
            &[],
            &[
                ("今日", "名詞"),
                ("は", "助詞"),
                ("せつ", "名詞"),
                ("メイ", "名詞"),
                ("する", "動詞"),
            ],
        );
        assert_eq!(
            targets,
            vec![
                target("つメイ", 4, 7),
                target("せつメイ", 3, 7),
                target("はせつメイ", 2, 7),
            ]
        );
    }

    #[test]
    fn a_prefix_does_not_start_with_a_small_kana_or_n_or_a_small_tsu() {
        // 「きょう」の途中（ょ）、「ん」「っ」からは始めない（語の頭にならない字）
        let targets = found(&[], &[("きょう", "名詞"), ("ナ", "名詞")]);
        assert_eq!(targets, vec![target("うナ", 2, 4), target("きょうナ", 0, 4)]);
        let targets = found(&[], &[("さんっ", "名詞"), ("ポ", "名詞")]);
        assert_eq!(targets, vec![target("さんっポ", 0, 4)]);
    }

    #[test]
    fn an_honorific_o_before_a_katakana_dictionary_word_is_an_established_spelling() {
        // 「お」「ご」＋辞書にある片仮名の語は、わざと片仮名で書く書き方（例: おススメ）
        let words = [("お", "接頭辞"), ("ススメ", "名詞"), ("です", "助動詞")];
        assert!(found(&["ススメ"], &words).is_empty());
        let words = [("ご", "接頭辞"), ("ハン", "名詞")];
        assert!(found(&["ハン"], &words).is_empty());
        // 片仮名が辞書にない語なら、切り替わりの打ち間違いとして確かめる
        let words = [("お", "接頭辞"), ("ンセイ", "名詞")];
        assert_eq!(found(&[], &words), vec![target("おンセイ", 0, 4)]);
        // 接頭辞でない「お」（語の途中）なら、片仮名が辞書にあっても確かめる
        let words = [("とお", "名詞"), ("ススメ", "名詞")];
        assert_eq!(found(&["ススメ"], &words).len(), 2);
    }

    #[test]
    fn a_switch_is_skipped_when_a_prefixed_run_is_itself_a_dictionary_word() {
        // 平仮名と片仮名の混ざった表記が辞書にある（決まった書き方）なら、その切り替わりは確かめない
        let words = [("ちょい", "副詞"), ("ワル", "名詞")];
        assert!(found(&["ちょいワル"], &words).is_empty());
        assert_eq!(
            found(&[], &words),
            vec![target("いワル", 2, 5), target("ちょいワル", 0, 5)]
        );
    }

    #[test]
    fn a_repeated_katakana_sound_word_is_not_a_target() {
        // 擬音語・擬態語（同じ2字以上を2回くり返す片仮名）は、片仮名で書くのがふつう
        let words = [("が", "助詞"), ("ドキドキ", "副詞"), ("する", "動詞")];
        assert!(found(&[], &words).is_empty());
        let words = [("と", "助詞"), ("ピカーピカー", "副詞")];
        assert!(found(&[], &words).is_empty());
        // くり返しでない（1字のくり返しも含む）なら確かめる
        let words = [("と", "助詞"), ("ドキリ", "副詞")];
        assert_eq!(found(&[], &words).len(), 1);
        let words = [("と", "助詞"), ("ササ", "名詞")];
        assert_eq!(found(&[], &words).len(), 1);
    }

    #[test]
    fn hiragana_only_and_katakana_only_words_and_katakana_followed_by_hiragana_are_not_targets() {
        assert!(found(&[], &[("ひらがな", "名詞"), ("だけ", "助詞")]).is_empty());
        assert!(found(&[], &[("カタカナ", "名詞"), ("。", "記号")]).is_empty());
        // 片仮名から平仮名への切り替わりは、送り仮名などでふつうにある
        assert!(found(&[], &[("メモ", "名詞"), ("する", "動詞")]).is_empty());
        // 平仮名の後の長音記号は、切り替わりとみなさない（例: すごーい の書き方）
        assert!(found(&[], &[("すご", "形容詞"), ("ーい", "形容詞")]).is_empty());
    }

    #[test]
    fn a_switch_inside_code_or_a_url_is_not_a_target() {
        let words = morphemes(&[("`", "記号"), ("せつ", "名詞"), ("メイ", "名詞"), ("`", "記号")]);
        let dictionary = Dictionary(Vec::new());
        assert!(mixed_kana_targets(&dictionary, "`せつメイ`", &words, &[])
            .expect("候補")
            .is_empty());
    }

    #[test]
    fn a_switch_touching_a_stray_latin_run_is_not_a_target() {
        // 「ks」はローマ字の打ち間違いの跡（romaji 段階が受け持つ）
        let words = morphemes(&[("せつ", "名詞"), ("メイ", "名詞"), ("ks", "名詞")]);
        let dictionary = Dictionary(Vec::new());
        assert!(mixed_kana_targets(&dictionary, "せつメイks", &words, &[])
            .expect("候補")
            .is_empty());
    }

    #[test]
    fn a_switch_overlapping_a_span_already_changed_is_not_a_target() {
        let words = morphemes(&[("今日", "名詞"), ("せつ", "名詞"), ("メイ", "名詞")]);
        let dictionary = Dictionary(Vec::new());
        let text = text_of(&words);
        let targets = mixed_kana_targets(&dictionary, &text, &words, &[Span::new(3, 4)]).expect("候補");
        assert!(targets.is_empty());
        // 離れた所の変更は関係ない（接していても重ならなければよい）
        let targets = mixed_kana_targets(&dictionary, &text, &words, &[Span::new(0, 2)]).expect("候補");
        assert_eq!(targets.len(), 2);
    }

    #[test]
    fn an_output_is_a_conversion_when_the_katakana_part_becomes_part_of_a_kanji_word() {
        for (original, output, expected) in [
            ("せつメイ", "説明", true),
            ("のよやク", "の予約", true),
            // 片仮名の一部だけが平仮名に残るのはよい（メ は「明」の一部になる）
            ("せつメイシタ", "説明した", true),
            // 片仮名の部分を平仮名にしただけで終わる（送り仮名や文末の助詞）
            ("かわいいネ", "可愛いね", false),
            ("たかイ", "高い", false),
            ("すごイヴ", "凄いゔ", false),
            ("ひろバー", "広ばー", false),
            // 漢字がない・片仮名が残る・元と同じ
            ("せつメイ", "せつめい", false),
            ("せつメイ", "説メイ", false),
            ("せつメイ", "せつメイ", false),
            // 前に付けた平仮名を、出力の頭にそのまま残す（平仮名は語の一部でなく、片仮名だけを漢字にした）
            ("おカネ", "お金", false),
            ("のビル", "の蒜", false),
            ("おンセン", "温泉", true),
        ] {
            assert_eq!(is_conversion_of(original, output), expected, "{original} → {output}");
        }
    }

    #[test]
    fn the_most_likely_conversion_is_picked_and_the_first_wins_a_tie() {
        let hypotheses = vec![
            ("せつめい".to_string(), -0.1),
            ("説明".to_string(), -1.0),
            ("節明".to_string(), -1.0),
            ("設命".to_string(), -2.0),
        ];
        let (text, margin) = best_kanji_conversion("せつメイ", -12.0, &hypotheses).expect("候補");
        assert_eq!(text, "説明");
        assert!((margin - 11.0).abs() < 1e-12);
        assert_eq!(best_kanji_conversion("せつメイ", -12.0, &hypotheses[..1]), None);
    }
}
