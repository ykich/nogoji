//! 段階1（方式C）: zenz で、同じ読みの漢字語の取り違えだけを直す。語ごとの確認は Python の `zenz_recheck` と同じ判定。
//! その後の、隣り合う2語か3語をまとめて確かめる処理（`stage1_merge`）は Rust だけにあり、Python に対応するものはない。
//!
//! 本番の設定 `both-m3-noproper` に固定している（語単位と文単位の余裕の小さいほうが 3 以上、固有名詞は直さない）。
//!
//! 流れ:
//! 1. 形態素解析で、漢字語とその読みを取り出す（コード・URL の中は除く）
//! 2. 語ごとに「左文脈・右文脈・読み」を zenz に渡し、ビーム探索で同じ読みの別の表記を探す
//! 3. 余裕（候補と元の表記の対数確率の差）が閾値以上で、文全体の読みが変わらないものだけを置き換える
//! 4. （Rust だけ）1字の漢字語とその隣の漢字語（2語、または1字の語を2つ以上含む3語）を、読みをつないで1語として
//!    2・3 と同じように確かめる（`stage1_merge`）
//! 5. （Rust だけ）入力の途中で平仮名から片仮名に切り替わったまま残った並び（例: 「せつメイ」）を、読みから
//!    変換し直す（`stage1_mixed_kana`）

use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{apply_edits, overlaps_any, protected_spans, DetailedMorpheme, Edit, Morpheme, ReadingError, Span};
use serde::Serialize;

use crate::error::{ModelError, ProofreadError};
use crate::stage1_merge::add_merged_edits;
use crate::stage1_mixed_kana::add_mixed_kana_edits;
use crate::zenz_text::{
    accepts, best_swap, build_prompt, is_kanji_word, is_katakana_reading, round4, sentence_span, stray_latin_spans,
    to_katakana, touches_any,
};

/// ビーム探索の幅（Python の `BEAM_WIDTH`）
pub const BEAM_WIDTH: usize = 4;
/// 出力は読みより長くならないのが普通。語彙にない漢字はバイト単位（最大3トークン）になるので余裕を持たせる
pub const MAX_NEW_TOKENS_MARGIN: usize = 4;
/// 本番の閾値（`both-m3`）
pub const THRESHOLD: f64 = 3.0;
/// 文単位の採点は、語単位の余裕がこの値以上の候補だけ（Python の `SENTENCE_SCORE_FLOOR`）
const SENTENCE_SCORE_FLOOR: f64 = 0.0;

/// かな漢字変換モデル（zenz）に求める操作。対数確率は自然対数。
pub trait KanaKanjiModel {
    /// 各出力の対数確率（終わりのトークンまで含めた合計）。
    fn score_outputs(&mut self, prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError>;
    /// ビーム探索で、終わりまで出力できた候補を (出力, 対数確率) で、確率の高い順に最大 `width` 件。
    fn beam(&mut self, prompt: &str, width: usize, max_new_tokens: usize) -> Result<Vec<(String, f64)>, ModelError>;

    /// romaji 段階の仮名漢字変換に使うビーム探索。`beam` と同じ手順（本物のモデルは、候補をまとめて評価して速くする）。
    /// 取り消されたら `Ok(None)`。既定の実装は、始める前に1回だけ確かめる（本物のモデルはビームの一歩ごとに確かめる）。
    fn beam_for_conversion(
        &mut self,
        prompt: &str,
        width: usize,
        max_new_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<(String, f64)>>, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        self.beam(prompt, width, max_new_tokens).map(Some)
    }

    /// 貪欲法の変換（全文ローマ字の段階。Python の `ZenzModel.greedy`）: いちばん確率の高いトークンを選び続けた出力。
    /// 終わりのトークン・`max_new_tokens`・コンテキストの上限のどれかで止める（終わりまで出なくても、そこまでの出力を返す）。
    /// 表記に戻せないバイトは U+FFFD にする（捨てない）。取り消されたら `Ok(None)`。
    fn greedy(
        &mut self,
        prompt: &str,
        max_new_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<String>, ModelError>;

    /// `score_outputs` と同じ点数。取り消し（`cancel`）を確かめながら採点し、取り消されたら `Ok(None)`。
    /// 既定の実装は、始める前に1回だけ確かめる（本物のモデルは、まとめた評価の塊（最大 31 個の出力）ごとに確かめる）。
    fn score_outputs_cancellable(
        &mut self,
        prompt: &str,
        outputs: &[&str],
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<f64>>, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        self.score_outputs(prompt, outputs).map(Some)
    }
}

/// 形態素解析（Sudachi、分割単位 C）。
pub trait Analyzer {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError>;
    /// 文全体の読み。読みのない語は表記のまま。
    fn reading(&self, text: &str) -> Result<String, ReadingError>;
    /// 辞書で、表記がちょうど `surface` の語の読み（片仮名。辞書の順）。romaji 段階が、隣の漢字語の別の読みに使う。
    /// 既定は辞書を引かない（文中の読みだけを使う）。
    fn dictionary_readings(&self, _surface: &str) -> Result<Vec<String>, ReadingError> {
        Ok(Vec::new())
    }

    /// 辞書を、解析せずに引いた (表記, 読み) の並び（SudachiPy の `Dictionary.lookup`。表記は入力を正規化したもの）。
    /// 全文ローマ字の段階が、表にない英単語か（`romaji_full::sudachi_english_word`）を見るのに使う。
    /// 既定は辞書を引かない（どの語も辞書にない扱い。偽の解析器のため）。
    fn dictionary_entries(&self, _surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
        Ok(Vec::new())
    }

    /// `tokenize` と同じ形態素に、辞書にない語（Sudachi の未知語。`is_oov()`）かを添えたもの。段階1 の、1字ずつに割れた
    /// 漢字を直す処理（`split_kanji`）が使う。既定の実装は置かない（読みからは決められない。sudachi.rs は未知語の読みを
    /// 表記と同じにするため）。偽の解析器も、どの語が辞書にないかを自分で決める。
    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError>;

    /// `tokenize_with_oov` に、辞書形（Sudachi の `dictionary_form()`）も添えたもの。意図どおりの直し（`intent_fix`）が使う。
    /// `None` は、この解析器が辞書形を求められない（既定。偽の解析器では、その処理を `not_implemented` で飛ばす）。
    fn tokenize_detailed(&self, _text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
        Ok(None)
    }
}

/// 段階1 が置き換えた1か所。位置は元の文の文字の番号。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stage1Edit {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    /// 採用に使った余裕（語単位と文単位の小さいほう。小数点以下4桁）。1字ずつに割れた漢字を直す処理（`split_kanji`）の
    /// 置き換えだけは、段階2 のモデルの採点の上げ幅（意味が違うので、ほかの置き換えの余裕と比べない）
    pub margin: f64,
}

/// 語1つを調べた結果（Python の候補ファイルの1件に相当。突き合わせの調査用）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Candidate {
    pub start: usize,
    pub end: usize,
    pub original: String,
    pub proper_noun: bool,
    pub original_logprob: Option<f64>,
    pub alternative: Option<String>,
    pub margin: Option<f64>,
    pub sentence_margin: Option<f64>,
    pub same_reading: Option<bool>,
    /// 長すぎてモデルに入らなかった
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stage1Output {
    pub text: String,
    pub edits: Vec<Stage1Edit>,
    /// 語ごとの確認の記録（Python の候補ファイルと同じ中身）
    pub candidates: Vec<Candidate>,
    /// 隣り合う2語か3語をまとめて確かめた記録（Rust だけ。`stage1_merge`）。`original` は語をつないだ表記。
    /// 2語の組（位置の順）の後に3語の並び（位置の順）が並ぶ
    pub merged_candidates: Vec<Candidate>,
    /// 平仮名から片仮名に切り替わったまま残った並びを確かめた記録（Rust だけ。`stage1_mixed_kana`）。
    /// `original` は前に付けた平仮名と片仮名の並び。切り替わりの位置の順に、前に付けた平仮名の短い順で並ぶ。
    /// `proper_noun` は、置き換えた後の語が固有名詞を含むか（元の並びの品詞ではない）
    pub mixed_kana_candidates: Vec<Candidate>,
}

/// 再変換で確かめる語。漢字語で、読みが片仮名で取れていて、コードや URL の外にあるもの。
///
/// 日本語に直接くっついた、小文字だけの英字の並び（打ち間違いの跡）に接する語も外す（Python の `find_targets` と同じ）。
/// 跡のそばの漢字は打ち間違いの一部であることが多く、同じ読みの別の漢字に変えると誤る（例: 「小さいk道」の「道」）。
pub fn find_targets<'a>(text: &str, morphemes: &'a [Morpheme]) -> Vec<&'a Morpheme> {
    let protected = protected_spans(text);
    let chars: Vec<char> = text.chars().collect();
    let stray = stray_latin_spans(&chars);
    morphemes
        .iter()
        .filter(|m| {
            let span = Span::new(m.start, m.end);
            is_kanji_word(&m.surface)
                && is_katakana_reading(&m.reading)
                && !overlaps_any(span, &protected)
                && !touches_any(span, &stray)
        })
        .collect()
}

/// モデルに渡す読み。漢字を含む語だけ辞書の読みにし、それ以外は表記を片仮名にするだけ。
pub fn model_reading(morphemes: &[&Morpheme]) -> String {
    morphemes
        .iter()
        .map(|m| {
            if nogoji_core::has_kanji(&m.surface) && !m.reading.is_empty() {
                m.reading.clone()
            } else {
                to_katakana(&m.surface)
            }
        })
        .collect()
}

fn slice(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

/// 文を読みから変換し直すときの、置き換え後の文と元の文の対数確率の差。
///
/// 文の境界をまたぐ語があるとき、文が長すぎてモデルに入らないときは `None`。
fn sentence_margin<M: KanaKanjiModel>(
    model: &mut M,
    chars: &[char],
    morphemes: &[Morpheme],
    target: &Morpheme,
    alternative: &str,
) -> Result<Option<f64>, ProofreadError> {
    let Some(span) = sentence_span(chars, target.start) else {
        return Ok(None);
    };
    let inside: Vec<&Morpheme> = morphemes
        .iter()
        .filter(|m| span.start <= m.start && m.end <= span.end)
        .collect();
    let covered: usize = inside.iter().map(|m| m.surface.chars().count()).sum();
    if covered != span.end - span.start {
        return Ok(None);
    }
    let original = slice(chars, span.start, span.end);
    let edit = Edit::new(target.start - span.start, target.end - span.start, alternative);
    let replaced = apply_edits(&original, &[edit])?;
    let left = slice(chars, 0, span.start);
    let right = slice(chars, span.end, chars.len());
    let Some(prompt) = build_prompt(&left, &right, &model_reading(&inside)) else {
        return Ok(None);
    };
    match model.score_outputs(&prompt, &[&original, &replaced]) {
        Ok(scores) => Ok(Some(scores[1] - scores[0])),
        Err(ModelError::ContextOverflow { .. }) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn empty_candidate(target: &Morpheme) -> Candidate {
    Candidate {
        start: target.start,
        end: target.end,
        original: target.surface.clone(),
        proper_noun: target.is_proper_noun(),
        original_logprob: None,
        alternative: None,
        margin: None,
        sentence_margin: None,
        same_reading: None,
        skipped: false,
    }
}

/// モデルが挙げた候補 (出力, 対数確率) から置き換えを1つ選ぶ関数。引数は (元の表記, 元の表記の対数確率, 候補)。
/// 返すのは (候補, 余裕)。
pub(crate) type PickSwap = fn(&str, f64, &[(String, f64)]) -> Option<(String, f64)>;

/// 語を再変換するときの決まり。どの候補を選ぶか（`pick`）と、文全体の読みを比べる前にそろえる関数（`normalize`）。
#[derive(Clone, Copy)]
pub(crate) struct SwapRules {
    pub(crate) pick: PickSwap,
    pub(crate) normalize: fn(&str) -> String,
}

/// 語ごとの確認と、2語か3語をまとめた確認の決まり（漢字語どうしの入れ替えだけ・読みはそのまま比べる）。
pub(crate) const KANJI_SWAP_RULES: SwapRules = SwapRules {
    pick: best_swap,
    normalize: str::to_string,
};

/// 出力を候補として残すかを決める関数（`check_target_with` の `keep`）。偽なら、その出力は選ぶ前に外す。
pub(crate) type KeepOutput<'a> = &'a dyn Fn(&str) -> Result<bool, ProofreadError>;

/// どの出力も外さない（語ごとの確認と、2語か3語をまとめた確認）。
fn keep_every_output(_output: &str) -> Result<bool, ProofreadError> {
    Ok(true)
}

/// 元の表記の対数確率と、ビーム探索の出力 (出力, 対数確率) の並び。
type Searched = (f64, Vec<(String, f64)>);

/// 語の候補（元の表記の対数確率と、ビーム探索の出力）を探す。
/// 余裕が `min_margin` に届きえない語（元の表記の確率が十分高い語）は探さない（`None`）。
fn search_swap<M: KanaKanjiModel>(
    model: &mut M,
    prompt: &str,
    target: &Morpheme,
    record: &mut Candidate,
    min_margin: f64,
) -> Result<Option<Searched>, ModelError> {
    let original_logprob = model.score_outputs(prompt, &[&target.surface])?[0];
    record.original_logprob = Some(round4(original_logprob));
    // どんな候補も対数確率は 0 以下なので、余裕は −original_logprob を超えない
    if -original_logprob < min_margin {
        return Ok(None);
    }
    let max_new_tokens = target.reading.chars().count() + MAX_NEW_TOKENS_MARGIN;
    let hypotheses = model.beam(prompt, BEAM_WIDTH, max_new_tokens)?;
    Ok(Some((original_logprob, hypotheses)))
}

/// `keep` で外した残りの出力から、`pick` で置き換えを1つ選ぶ。
fn pick_kept(
    surface: &str,
    original_logprob: f64,
    hypotheses: Vec<(String, f64)>,
    pick: PickSwap,
    keep: KeepOutput,
) -> Result<Option<(String, f64)>, ProofreadError> {
    let mut kept = Vec::new();
    for hypothesis in hypotheses {
        if keep(&hypothesis.0)? {
            kept.push(hypothesis);
        }
    }
    Ok(pick(surface, original_logprob, &kept))
}

pub(crate) struct TextContext<'a> {
    pub(crate) text: &'a str,
    pub(crate) chars: &'a [char],
    pub(crate) morphemes: &'a [Morpheme],
    pub(crate) original_reading: &'a str,
}

/// 1語を再変換し、置き換えの候補と余裕を記録する。モデルに入らない語は skipped にして先へ進む。
pub(crate) fn check_target<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    target: &Morpheme,
    min_margin: f64,
) -> Result<Candidate, ProofreadError> {
    check_target_with(
        model,
        analyzer,
        context,
        target,
        min_margin,
        KANJI_SWAP_RULES,
        &keep_every_output,
    )
}

/// `check_target` を、候補の選び方と読みのそろえ方（`rules`）を変えて行う。
/// ビーム探索の出力のうち `keep` が偽のものは、選ぶ前に外す。
pub(crate) fn check_target_with<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    target: &Morpheme,
    min_margin: f64,
    rules: SwapRules,
    keep: KeepOutput,
) -> Result<Candidate, ProofreadError> {
    let chars = context.chars;
    let mut record = empty_candidate(target);
    let left = slice(chars, 0, target.start);
    let right = slice(chars, target.end, chars.len());
    let Some(prompt) = build_prompt(&left, &right, &target.reading) else {
        return Ok(record);
    };
    let searched = match search_swap(model, &prompt, target, &mut record, min_margin) {
        Ok(searched) => searched,
        Err(ModelError::ContextOverflow { .. }) => {
            return Ok(Candidate {
                skipped: true,
                ..record
            })
        }
        Err(error) => return Err(error.into()),
    };
    let Some((original_logprob, hypotheses)) = searched else {
        return Ok(record);
    };
    let Some((alternative, margin)) = pick_kept(&target.surface, original_logprob, hypotheses, rules.pick, keep)?
    else {
        return Ok(record);
    };
    let replaced = apply_edits(
        context.text,
        &[Edit::new(target.start, target.end, alternative.as_str())],
    )?;
    let normalize = rules.normalize;
    record.same_reading = Some(normalize(&analyzer.reading(&replaced)?) == normalize(context.original_reading));
    if margin >= SENTENCE_SCORE_FLOOR {
        let sentence = sentence_margin(model, chars, context.morphemes, target, &alternative)?;
        record.sentence_margin = sentence.map(round4);
    }
    record.margin = Some(round4(margin));
    record.alternative = Some(alternative);
    Ok(record)
}

/// `both` の余裕（語単位と文単位の小さいほう。どちらかが欠けていれば `None`）。
fn effective_margin(candidate: &Candidate) -> Option<f64> {
    Some(candidate.margin?.min(candidate.sentence_margin?))
}

/// 採用する置き換えを、余裕の大きい順に選ぶ（同点は元の順）。読みが変わるもの・固有名詞は採用しない。
pub fn select_edits(candidates: &[Candidate], threshold: f64) -> Vec<(Edit, f64)> {
    let mut chosen: Vec<(Edit, f64)> = candidates
        .iter()
        .filter(|c| c.same_reading == Some(true) && !c.proper_noun)
        .filter_map(|c| {
            let margin = effective_margin(c)?;
            let alternative = c.alternative.as_deref()?;
            accepts(Some(margin), threshold).then(|| (Edit::new(c.start, c.end, alternative), margin))
        })
        .collect();
    chosen.sort_by(|a, b| b.1.total_cmp(&a.1));
    chosen
}

/// 置き換えを先頭から順に足していき、文全体の読みが変わらないものだけを残す。
pub fn keep_reading_preserving<A: Analyzer>(
    analyzer: &A,
    text: &str,
    original_reading: &str,
    edits: Vec<(Edit, f64)>,
) -> Result<Vec<(Edit, f64)>, ProofreadError> {
    let mut kept: Vec<(Edit, f64)> = Vec::new();
    for candidate in edits {
        let mut trial: Vec<Edit> = kept.iter().map(|(edit, _)| edit.clone()).collect();
        trial.push(candidate.0.clone());
        if analyzer.reading(&apply_edits(text, &trial)?)? == original_reading {
            kept.push(candidate);
        }
    }
    Ok(kept)
}

pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<(), ProofreadError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ProofreadError::Cancelled);
    }
    Ok(())
}

/// 段階1 の設定が不正。
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum SettingsError {
    /// 閾値は 0 以上の有限の数（NaN・無限大・負の数は使えない）
    #[error("段階1 の閾値は 0 以上の有限の数: {0}")]
    InvalidThreshold(f64),
}

/// 段階1 の設定。既定値は本番の設定（`both-m3-noproper`）。
///
/// 欄は外から書き換えられない。作るのは `Stage1Settings::new`（値を確かめる）か `default()` だけなので、
/// 不正な閾値の設定は作れない（どの関数に渡しても、確かめ直す必要がない）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Stage1Settings {
    threshold: f64,
}

impl Stage1Settings {
    /// 置き換える余裕（語単位と文単位の小さいほう）の下限を `threshold` にした設定。
    /// 下げるほど多く直し、正しい文を変えることも増える。0 以上の有限の数でなければ `SettingsError`。
    pub fn new(threshold: f64) -> Result<Self, SettingsError> {
        if threshold.is_finite() && threshold >= 0.0 {
            Ok(Self { threshold })
        } else {
            Err(SettingsError::InvalidThreshold(threshold))
        }
    }

    pub fn threshold(&self) -> f64 {
        self.threshold
    }
}

impl Default for Stage1Settings {
    fn default() -> Self {
        Self { threshold: THRESHOLD }
    }
}

/// 段階1 を実行する（本番の設定）。取り消し（`cancel`）は語ごとに確かめる。
pub fn run_stage1<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    cancel: &AtomicBool,
) -> Result<Stage1Output, ProofreadError> {
    run_stage1_with_settings(model, analyzer, text, &Stage1Settings::default(), cancel)
}

/// 段階1 を、設定（閾値）を変えて実行する。1字ずつに割れた漢字を直す処理（`split_kanji`）は通さない
/// （通すのは、段階2 の採点を持つ `Pipeline::proofread` の流れ。`run_stage1_locked` を使う）。
pub fn run_stage1_with_settings<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    settings: &Stage1Settings,
    cancel: &AtomicBool,
) -> Result<Stage1Output, ProofreadError> {
    run_stage1_locked(model, analyzer, text, settings, Vec::new(), cancel)
}

/// 語ごとの確認（`locked` に重なる語は確かめない）。取り消しは語ごとに確かめる。
fn check_words<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    context: &TextContext,
    threshold: f64,
    locked: &[Span],
    cancel: &AtomicBool,
) -> Result<Vec<Candidate>, ProofreadError> {
    let mut candidates = Vec::new();
    for target in find_targets(context.text, context.morphemes) {
        if overlaps_any(Span::new(target.start, target.end), locked) {
            continue;
        }
        check_cancel(cancel)?;
        // 閾値に届きえない語は探さない（Python の --min-margin。結果は変わらず、速くなるだけ）
        candidates.push(check_target(model, analyzer, context, target, threshold)?);
    }
    Ok(candidates)
}

/// 残した置き換え `kept` と先に決めた置き換え `locked` を、位置の順に並べた段階1 の置き換え。
fn applied_edits(chars: &[char], kept: Vec<(Edit, f64)>, locked: Vec<Stage1Edit>) -> Vec<Stage1Edit> {
    let mut applied: Vec<Stage1Edit> = kept
        .into_iter()
        .map(|(edit, margin)| Stage1Edit {
            start: edit.start,
            end: edit.end,
            before: slice(chars, edit.start, edit.end),
            after: edit.replacement,
            margin,
        })
        .chain(locked)
        .collect();
    applied.sort_by_key(|edit| edit.start);
    applied
}

/// 段階1 を、先に決めた置き換え `locked`（1字ずつに割れた漢字を直す処理の置き換え。位置は `text` の文字の番号）を
/// 動かさずに実行する。`locked` に重なる語・並びは、どの確認でも確かめない。`locked` は文全体の読みの確認に入れず
/// （読みを変える置き換えなので）、最後に、ほかの置き換えといっしょに当てる（`edits` にも入る）。
pub(crate) fn run_stage1_locked<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    settings: &Stage1Settings,
    locked: Vec<Stage1Edit>,
    cancel: &AtomicBool,
) -> Result<Stage1Output, ProofreadError> {
    let locked_spans: Vec<Span> = locked.iter().map(|edit| Span::new(edit.start, edit.end)).collect();
    let morphemes = analyzer.tokenize(text)?;
    let original_reading = analyzer.reading(text)?;
    let chars: Vec<char> = text.chars().collect();
    let context = TextContext {
        text,
        chars: &chars,
        morphemes: &morphemes,
        original_reading: &original_reading,
    };
    let candidates = check_words(model, analyzer, &context, settings.threshold, &locked_spans, cancel)?;
    let selected = select_edits(&candidates, settings.threshold);
    let kept = keep_reading_preserving(analyzer, text, &original_reading, selected)?;
    // ここから Python に対応する処理はない（Rust だけ）: 隣り合う2語か3語をまとめて確かめる
    let threshold = settings.threshold;
    let (kept, merged_candidates) =
        add_merged_edits(model, analyzer, &context, threshold, cancel, kept, &locked_spans)?;
    // （Rust だけ）平仮名から片仮名に切り替わったまま残った並びを確かめる
    let (kept, mixed_kana_candidates) =
        add_mixed_kana_edits(model, analyzer, &context, threshold, cancel, kept, &locked_spans)?;
    let applied = applied_edits(&chars, kept, locked);
    let edits: Vec<Edit> = applied
        .iter()
        .map(|e| Edit::new(e.start, e.end, e.after.as_str()))
        .collect();
    let output = apply_edits(text, &edits)?;
    Ok(Stage1Output {
        text: output,
        edits: applied,
        candidates,
        merged_candidates,
        mixed_kana_candidates,
    })
}
