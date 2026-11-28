//! 全文ローマ字の段階 → 段階1 → romaji 段階 → 段階2 → 絞り込み、の順に通す（2つのローマ字の段階は、どちらも
//! `RomajiSettings.enabled` のときだけ通す）。モデルは trait の向こうにあるので、偽物のモデルでも試せる。
//!
//! 入口は2種類あり、romaji 段階の既定が違う:
//! - `Pipeline::proofread` と `proofread_full`（`Proofreader::proofread` が使う）… romaji 段階を設定どおりに通す（既定は通す）
//! - 関数の `proofread` / `proofread_with` / `proofread_with_settings` / `proofread_stage1_only` … **romaji なしの旧経路**。
//!   romaji 段階を足す前の流れ（段階1 → 段階2 → 絞り込み）のまま。突き合わせと試験のために残している

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_core::{
    apply_edits, final_output, Edit, FilterOptions, KeptEdit, RevertReason, RevertedChange, Span, SplitMode,
    Stage2Outcome, Stage2Status,
};
use serde::Serialize;

use crate::error::ProofreadError;
use crate::kanji_deletion::revert_kanji_deletions;
pub use crate::pipeline_romaji::RomajiInputs;
use crate::pipeline_romaji::{first_stages, protected_windows, FirstStages};
use crate::romaji::{run_romaji, RomajiEdit, RomajiOutput, RomajiSettings};
use crate::romaji_full::{
    judge_output, run_romaji_full_with, JudgedOutput, LineScore, RomajiFullError, RomajiFullOutput, UserWordTables,
};
use crate::stage1::{run_stage1_with_settings, Analyzer, KanaKanjiModel, Stage1Output, Stage1Settings};
use crate::stage2::{run_stage2, SkippedLine, Stage2Output, TextGenerator};

/// 段階2 に渡す単位（本番は行ごと。Python の `--split lines`）
pub const STAGE2_SPLIT: SplitMode = SplitMode::Lines;

/// 各段階にかかった時間（ミリ秒）。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Timings {
    pub stage1_ms: f64,
    /// 全文ローマ字の段階（通さなかったときは `None`）。判定役は含めない
    pub romaji_full_ms: Option<f64>,
    /// 全文ローマ字の段階の判定役（通さなかったとき・採点できないとき（段階2 なし・読み込みのときに romaji 段階がオフ・
    /// 判定役を切って読み込んだ）と、通したが判定しなかったとき（当てた並びがない・長すぎる文・記録が文と合わない）は `None`）
    pub romaji_judge_ms: Option<f64>,
    /// romaji 段階（通さなかったときは `None`）
    pub romaji_ms: Option<f64>,
    pub stage2_ms: f64,
    pub filter_ms: f64,
    pub total_ms: f64,
}

/// 校閲1回の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProofreadResult {
    /// 段階1（zenz）の出力と、置き換えた箇所（位置は段階1 の入力の文字の番号。全文ローマ字の段階を通したときは
    /// その出力、通さなかったときは元の文）
    pub stage1: Stage1Output,
    /// 全文ローマ字の段階の出力と、並びごとの記録（位置は元の文の文字の番号）。段階を通さなかったときは `None`
    pub romaji_full: Option<RomajiFullOutput>,
    /// 全文ローマ字の段階が失敗して、段階を飛ばしたときのエラーの説明（文は含まない）。アプリは記録に残す
    pub romaji_full_error: Option<String>,
    /// 全文ローマ字の段階の判定役が（取り消しのほかで）失敗して、判定せずに fixer の出力を使ったか。
    /// 全文ローマ字の段階そのものの失敗（`romaji_full_error`）とは分ける。アプリは有無だけを記録に残す
    pub romaji_judge_failed: bool,
    /// romaji 段階の出力と、直した箇所（位置は段階1 の出力の文字の番号）。段階を通さなかったときは `None`
    pub romaji: Option<RomajiOutput>,
    /// 段階2（方式Q）の生の出力（絞り込みの前）。段階1 だけで動かしたときは `None`
    pub stage2: Option<Stage2Output>,
    /// 絞り込みの結果。`outcome.text` は Python の filtered の出力と同じ（空・付け足しありのときは生の出力のまま）。
    /// ただし、漢字の隣から漢字を消しただけの変更は、漢字を足す変更がほかになければ戻してある（`kanji_deletion`。Rust だけ。理由は `KanjiDeleted`）。
    /// 段階1 だけで動かしたときは `None`
    pub outcome: Option<Stage2Outcome>,
    /// アプリに見せる最終的な文。絞り込みが失敗（空・付け足しあり）なら、段階2 に渡した文（romaji 段階の出力。
    /// romaji 段階を通さないときは段階1 の出力）。段階2 がないときは、段階2 に渡すはずだった文そのもの（絞り込みは通さない）
    pub final_text: String,
    pub timings: Timings,
}

impl ProofreadResult {
    /// 段階2 の変更のうち、絞り込みで元に戻したもの（位置は段階2 に渡した文 `stage2_input()` の文字の番号）。
    pub fn reverted(&self) -> &[RevertedChange] {
        self.outcome.as_ref().map_or(&[], |outcome| outcome.reverted.as_slice())
    }

    /// romaji 段階が直した箇所（段階を通さなかったときは空）。
    pub fn romaji_edits(&self) -> &[RomajiEdit] {
        self.romaji.as_ref().map_or(&[], |romaji| romaji.edits.as_slice())
    }

    /// 段階2 に渡した文（段階2 の基準の文）。romaji 段階の出力、通さなかったときは段階1 の出力。
    pub fn stage2_input(&self) -> &str {
        self.romaji.as_ref().map_or(&self.stage1.text, |romaji| &romaji.text)
    }

    /// 段階2 を通したか（`false` なら段階1 だけ）。
    pub fn stage2_ran(&self) -> bool {
        self.stage2.is_some()
    }

    /// 段階2 で直さなかった（段階1 の出力のまま残した）行。アプリはこれを差分のウィンドウに出す。段階1 だけのときは空。
    pub fn unproofread_lines(&self) -> &[SkippedLine] {
        self.stage2
            .as_ref()
            .map_or(&[], |stage2| stage2.skipped_lines.as_slice())
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// 段階2 の生の出力を絞り込み、アプリに見せる文を決める。
pub fn finish(stage1_text: &str, stage2_text: &str) -> Result<(Stage2Outcome, String), ProofreadError> {
    finish_protecting(stage1_text, stage2_text, &[])
}

/// 変更 [start, end) が、範囲のどれかと重なるか、接しているか（挿入も、範囲の端なら接するとみなす）。
fn touches(start: usize, end: usize, spans: &[Span]) -> bool {
    spans.iter().any(|span| start <= span.end && span.start <= end)
}

/// `finish` に加えて、`protected`（romaji 段階が直した窓。位置は `base` の文字の番号）に重なる・接する段階2 の変更を戻す。
/// その後、漢字の隣から漢字を消しただけの変更を戻す（`kanji_deletion`。Rust だけ。`finish` も通る）。
///
/// romaji 段階が直した所は romaji 段階を信じる。段階2 は、直した後の文を誤りと見て書き換えることがある
/// （例: 「おくりました」→「おきました」）。窓の外で離れた所の段階2 の直しは残す。
pub fn finish_protecting(
    base: &str,
    stage2_text: &str,
    protected: &[Span],
) -> Result<(Stage2Outcome, String), ProofreadError> {
    let mut outcome = final_output(base, stage2_text, &FilterOptions::default())?;
    if outcome.status == Stage2Status::Filtered && !protected.is_empty() {
        let (reverted, kept): (Vec<KeptEdit>, Vec<KeptEdit>) = std::mem::take(&mut outcome.kept)
            .into_iter()
            .partition(|edit| touches(edit.start, edit.end, protected));
        if !reverted.is_empty() {
            let edits: Vec<Edit> = kept
                .iter()
                .map(|e| Edit::new(e.start, e.end, e.after.clone()))
                .collect();
            outcome.text = apply_edits(base, &edits)?;
            outcome.reverted.extend(reverted.into_iter().map(|e| RevertedChange {
                start: e.start,
                end: e.end,
                before: e.before,
                after: e.after,
                reason: RevertReason::RomajiFixed,
            }));
            outcome.reverted.sort_by_key(|change| (change.start, change.end));
        }
        outcome.kept = kept;
    }
    // ここから Python に対応する処理はない（Rust だけ）: 漢字の隣から漢字を消しただけの変更を戻す
    let outcome = revert_kanji_deletions(base, outcome)?;
    let final_text = outcome.accepted_text().unwrap_or(base).to_string();
    Ok((outcome, final_text))
}

/// **romaji なしの旧経路**。段階1 → 段階2 → 絞り込みを通す（段階1 は本番の設定）。
pub fn proofread_with<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    generator: &mut G,
    text: &str,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    proofread_with_settings(
        zenz,
        analyzer,
        Some(generator),
        text,
        &Stage1Settings::default(),
        cancel,
    )
}

/// **romaji なしの旧経路**。段階2 のモデルがあれば段階1 → 段階2 → 絞り込みを、なければ段階1 だけを通す（段階1 は本番の設定）。
pub fn proofread<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    generator: Option<&mut G>,
    text: &str,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    proofread_with_settings(zenz, analyzer, generator, text, &Stage1Settings::default(), cancel)
}

/// **romaji なしの旧経路**。`proofread` の、段階1 の設定（閾値）を変えられる形。romaji 段階を通すときは `proofread_full`。
pub fn proofread_with_settings<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    generator: Option<&mut G>,
    text: &str,
    settings: &Stage1Settings,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    let off = RomajiSettings { enabled: false };
    proofread_full(zenz, analyzer, generator, text, settings, &off, cancel)
}

/// 全文ローマ字の段階 → 段階1 → romaji 段階 → 段階2 → 絞り込み（`Proofreader::proofread` の中身）。
///
/// - 2つのローマ字の段階は `romaji.enabled` のときだけ通す。段階2 と絞り込みの基準の文は、romaji 段階の出力
///   （ローマ字の段階の直しは、絞り込みで戻されない。段階2 がそこに重なる・接する変更をしたら戻す）
/// - 全文ローマ字の段階が失敗したら（取り消しのほか）、段階を飛ばして先へ進む（`romaji_full_error` に残す）
/// - 段階2 のモデルがなければ、段階2 と絞り込みは通さない（romaji 段階は通す。`final_text` は romaji 段階の出力）
pub fn proofread_full<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    generator: Option<&mut G>,
    text: &str,
    settings: &Stage1Settings,
    romaji: &RomajiSettings,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    let romaji = RomajiInputs {
        settings: *romaji,
        user_words: None,
    };
    proofread_full_with(zenz, analyzer, generator, text, settings, romaji, cancel)
}

/// `proofread_full` に、全文ローマ字の段階の利用者の語（`RomajiInputs::user_words`）を足したもの。
/// 利用者の語で直した並び（くっついた語の表記を含む）は、ほかの直した並びと同じく段階2 から守る。
pub fn proofread_full_with<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    generator: Option<&mut G>,
    text: &str,
    settings: &Stage1Settings,
    romaji: RomajiInputs,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    let started = Instant::now();
    let mut generator = generator;
    // 判定役は段階2 のモデルの採点を使う（段階2 がなければ通さない）。借りるのは段階1 までのあいだだけ
    let scorer = generator.as_deref_mut().and_then(TextGenerator::line_scorer);
    let first = first_stages(zenz, analyzer, text, settings, romaji, scorer, cancel)?;
    let protected = protected_windows(&first);
    let FirstStages {
        stage1,
        full: romaji_full,
        full_windows: _,
        full_error: romaji_full_error,
        judge_failed: romaji_judge_failed,
        fixed: romaji,
        mut timings,
    } = first;
    let base = romaji.as_ref().map_or(stage1.text.clone(), |r| r.text.clone());
    let Some(generator) = generator else {
        timings.total_ms = elapsed_ms(started);
        return Ok(ProofreadResult {
            stage1,
            romaji_full,
            romaji_full_error,
            romaji_judge_failed,
            romaji,
            stage2: None,
            outcome: None,
            final_text: base,
            timings,
        });
    };
    let stage2_started = Instant::now();
    let stage2 = run_stage2(generator, &base, STAGE2_SPLIT, cancel)?;
    timings.stage2_ms = elapsed_ms(stage2_started);
    let filter_started = Instant::now();
    let (outcome, final_text) = finish_protecting(&base, &stage2.text, &protected)?;
    timings.filter_ms = elapsed_ms(filter_started);
    timings.total_ms = elapsed_ms(started);
    Ok(ProofreadResult {
        stage1,
        romaji_full,
        romaji_full_error,
        romaji_judge_failed,
        romaji,
        stage2: Some(stage2),
        outcome: Some(outcome),
        final_text,
        timings,
    })
}

/// **romaji なしの旧経路**。段階1 だけを通す（段階1 は本番の設定）。アプリの段階2 なしの設定は `Pipeline` を使う（romaji 段階は通す）。
pub fn proofread_stage1_only<M, A>(
    zenz: &mut M,
    analyzer: &A,
    text: &str,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
{
    let none: Option<&mut NoGenerator> = None;
    proofread_with_settings(zenz, analyzer, none, text, &Stage1Settings::default(), cancel)
}

/// 段階2 のモデルを渡さないときの型（呼ばれることはない）。
enum NoGenerator {}

impl TextGenerator for NoGenerator {
    fn count_tokens(&mut self, _text: &str) -> Result<usize, crate::error::ModelError> {
        match *self {}
    }

    fn generate(
        &mut self,
        _prompt: &[crate::q_format::PromptPart],
        _max_tokens: usize,
        _cancel: &AtomicBool,
    ) -> Result<crate::stage2::Generation, crate::error::ModelError> {
        match *self {}
    }
}

/// 読み込んだ部品（段階1 のモデル・形態素解析・段階2 のモデル）と、段階1 の設定をまとめたもの。
///
/// `Proofreader` はこれを実際のモデルで持つ。設定は読み込み直さずに `set_stage1_settings` で変えられる。
pub struct Pipeline<M, A, G> {
    zenz: M,
    analyzer: A,
    generator: Option<G>,
    settings: Stage1Settings,
    romaji: RomajiSettings,
    /// 全文ローマ字の段階の利用者の語（同梱の表から作ったもの）。既定は空
    user_words: UserWordTables,
}

impl<M: KanaKanjiModel, A: Analyzer, G: TextGenerator> Pipeline<M, A, G> {
    /// `generator` が `None` なら段階2 なしで動く。romaji 段階は既定で通す（`set_romaji_settings` で変える）。
    pub fn new(zenz: M, analyzer: A, generator: Option<G>, settings: Stage1Settings) -> Self {
        Self {
            zenz,
            analyzer,
            generator,
            settings,
            romaji: RomajiSettings::default(),
            user_words: UserWordTables::default(),
        }
    }

    /// 全文ローマ字の段階の利用者の語を入れ替える。次の呼び出しから効く。表は必ず同梱の表から作る
    /// （`UserWordTables::new(words, bundled_table())`。段階は同梱の表で動くので、別の表から作ると語が食い違う）。
    pub fn set_user_words(&mut self, user_words: UserWordTables) {
        self.user_words = user_words;
    }

    pub fn user_words(&self) -> &UserWordTables {
        &self.user_words
    }

    pub fn romaji_settings(&self) -> RomajiSettings {
        self.romaji
    }

    /// romaji 段階を通すかを変える。次の呼び出しから効く。
    pub fn set_romaji_settings(&mut self, romaji: RomajiSettings) {
        self.romaji = romaji;
    }

    pub fn stage1_settings(&self) -> Stage1Settings {
        self.settings
    }

    /// 段階1 の設定（閾値）を変える。次の呼び出しから効く（`Stage1Settings` は作るときに確かめてあるので、失敗しない）。
    pub fn set_stage1_settings(&mut self, settings: Stage1Settings) {
        self.settings = settings;
    }

    pub fn has_stage2(&self) -> bool {
        self.generator.is_some()
    }

    /// 全文ローマ字の段階 → 段階1 → romaji 段階 → 段階2 → 絞り込み（段階2 がなければ段階2 と絞り込みを飛ばす）。
    pub fn proofread(&mut self, text: &str, cancel: &AtomicBool) -> Result<ProofreadResult, ProofreadError> {
        let settings = self.settings;
        let romaji = RomajiInputs {
            settings: self.romaji,
            user_words: Some(&self.user_words),
        };
        proofread_full_with(
            &mut self.zenz,
            &self.analyzer,
            self.generator.as_mut(),
            text,
            &settings,
            romaji,
            cancel,
        )
    }

    /// romaji 段階だけ（段階1 を通さない。突き合わせ・調査用）。`threshold` は採用する余裕の下限。
    pub fn romaji(&mut self, text: &str, threshold: f64, cancel: &AtomicBool) -> Result<RomajiOutput, ProofreadError> {
        run_romaji(&mut self.zenz, &self.analyzer, text, threshold, cancel)
    }

    /// 全文ローマ字の段階だけ（段階1 も romaji 段階も通さない。Python の試作との突き合わせ用）。今の利用者の語を使う。
    pub fn romaji_full(
        &mut self,
        text: &str,
        threshold: f64,
        cancel: &AtomicBool,
    ) -> Result<RomajiFullOutput, RomajiFullError> {
        let user = Some(&self.user_words);
        run_romaji_full_with(&mut self.zenz, &self.analyzer, text, threshold, cancel, user)
    }

    /// `romaji_full` の、利用者の語を呼び出しごとに渡すもの（`None` なら語なし。Python の `fixer_for_row`）。
    pub fn romaji_full_with(
        &mut self,
        text: &str,
        threshold: f64,
        cancel: &AtomicBool,
        user: Option<&UserWordTables>,
    ) -> Result<RomajiFullOutput, RomajiFullError> {
        run_romaji_full_with(&mut self.zenz, &self.analyzer, text, threshold, cancel, user)
    }

    /// 全文ローマ字の段階の出力 `fixed`（元の文 `source` を直したもの）に、判定役を通す（Python の `judge_row`）。
    /// 採点できない（段階2 のモデルがない・採点のコンテキストがない）ときは `Ok(None)`。
    pub fn judge_romaji_full(
        &mut self,
        source: &str,
        fixed: &RomajiFullOutput,
        cancel: &AtomicBool,
    ) -> Result<Option<JudgedOutput>, RomajiFullError> {
        let Some(scorer) = self.generator.as_mut().and_then(TextGenerator::line_scorer) else {
            return Ok(None);
        };
        judge_output(source, fixed, scorer, cancel).map(Some)
    }

    /// 判定役の採点だけ（1行。Python の `SarashinaScorer.score` との突き合わせ用）。採点できないときは `None`。
    pub fn score_line(&mut self, line: &str) -> Option<Result<LineScore, crate::error::ModelError>> {
        let scorer = self.generator.as_mut().and_then(TextGenerator::line_scorer)?;
        Some(scorer.score_line(line))
    }

    /// 段階1 だけ（今の設定で）。
    pub fn stage1(&mut self, text: &str, cancel: &AtomicBool) -> Result<Stage1Output, ProofreadError> {
        let settings = self.settings;
        run_stage1_with_settings(&mut self.zenz, &self.analyzer, text, &settings, cancel)
    }

    /// 段階2 だけ（行ごと）。段階2 がなければ `ProofreadError::Stage2Disabled`。
    pub fn stage2(&mut self, text: &str, cancel: &AtomicBool) -> Result<Stage2Output, ProofreadError> {
        let generator = self.generator.as_mut().ok_or(ProofreadError::Stage2Disabled)?;
        run_stage2(generator, text, STAGE2_SPLIT, cancel)
    }
}
