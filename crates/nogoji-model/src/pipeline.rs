//! 全文ローマ字の段階 → 段階1（最初に、1字ずつに割れた漢字を直す処理（`split_kanji`。Rust だけ））→ romaji 段階 → 段階2
//! → 絞り込み（最後に、漢字を足す変更（`kanji_addition`）、半分だけ残った書き換えのもう半分（`orphan_half`）、
//! 漢字の削除（`kanji_deletion`）を戻す。どれも Rust だけ）
//! → 採点で戻す処理（`score_gate`。Rust だけ）→ 意図どおりの直し（`intent_fix`。仮名1字の打ち間違いを直す。Rust だけ）
//! → ひらがなにする処理（`kana_style`。Rust だけ）、の順に通す
//! （2つのローマ字の段階は、どちらも `RomajiSettings.enabled` のときだけ通す。採点で戻す処理と意図どおりの直しは、
//! 段階2 のモデルが採点できるときだけ通す。ひらがなにする処理は `Pipeline::proofread` だけが、`KanaStyleSettings.enabled` のときに通す）。
//! モデルは trait の向こうにあるので、偽物のモデルでも試せる。
//!
//! 入口は2種類あり、romaji 段階の既定が違う:
//! - `Pipeline::proofread`（`Proofreader::proofread` が使う）と `proofread_full` … romaji 段階を設定どおりに通す（既定は通す）。
//!   ひらがなにする処理を通すのは `Pipeline::proofread` だけ（`proofread_full` は Python との突き合わせ用に通さない）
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
use crate::intent_fix::{apply_intent_fix, run_step as intent_fix_step, IntentFixOutput};
use crate::kana_style::{run_kana_style, KanaStyleOutput, KanaStyleSettings};
use crate::kanji_addition::revert_kanji_additions;
use crate::kanji_deletion::revert_kanji_deletions;
use crate::orphan_half::revert_orphan_halves;
pub use crate::pipeline_romaji::RomajiInputs;
use crate::pipeline_romaji::{first_stages, protected_windows, Scoring};
use crate::romaji::{run_romaji, RomajiEdit, RomajiOutput, RomajiSettings};
use crate::romaji_full::{
    judge_output, run_romaji_full_with, JudgedOutput, LineScore, LineScorer, RomajiFullError, RomajiFullOutput,
    UserWordTables,
};
use crate::score_gate::{revert_low_score_gains, ScoreGateStats};
use crate::split_kanji::{KanjiReadingIndex, SplitKanjiOutput};
use crate::stage1::{check_cancel, run_stage1_with_settings, Analyzer, KanaKanjiModel, Stage1Output, Stage1Settings};
use crate::stage2::{run_stage2, SkippedLine, Stage2Output, TextGenerator};

/// 段階2 に渡す単位（本番は行ごと。Python の `--split lines`）
pub const STAGE2_SPLIT: SplitMode = SplitMode::Lines;

/// 各段階にかかった時間（ミリ秒）。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Timings {
    /// 段階1（1字ずつに割れた漢字を直す処理は含めない）
    pub stage1_ms: f64,
    /// 1字ずつに割れた漢字を直す処理（`split_kanji`。Rust だけ）。通さなかったとき（採点か読みの索引がない）は `None`
    pub split_kanji_ms: Option<f64>,
    /// 全文ローマ字の段階（通さなかったときは `None`）。判定役は含めない
    pub romaji_full_ms: Option<f64>,
    /// 全文ローマ字の段階の判定役（通さなかったとき・採点できないとき（段階2 なし・採点のコンテキストを作れずに
    /// 判定役を切って読み込んだ）と、通したが判定しなかったとき（当てた並びがない・長すぎる文・記録が文と合わない）は `None`）
    pub romaji_judge_ms: Option<f64>,
    /// romaji 段階（通さなかったときは `None`）
    pub romaji_ms: Option<f64>,
    pub stage2_ms: f64,
    /// 絞り込み（romaji の窓・漢字を足す変更・半分だけ残った書き換え・漢字の削除を戻すところまで。採点で戻す処理は含めない）
    pub filter_ms: f64,
    /// 段階2 の変更を採点で戻す処理（`score_gate`。Rust だけ）。採点できない（段階2 がない・採点のコンテキストがない）
    /// ときは `None`
    pub score_gate_ms: Option<f64>,
    /// 意図どおりの直し（`intent_fix`。Rust だけ）。採点できない（段階2 がない・採点のコンテキストがない）ときは `None`
    pub intent_fix_ms: Option<f64>,
    /// ひらがなにする処理（`kana_style`。Rust だけ）。通さなかったときは `None`
    pub kana_style_ms: Option<f64>,
    pub total_ms: f64,
}

/// 校閲1回の結果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProofreadResult {
    /// 段階1（zenz）の出力と、置き換えた箇所（位置は段階1 の入力の文字の番号。全文ローマ字の段階を通したときは
    /// その出力、通さなかったときは元の文）
    pub stage1: Stage1Output,
    /// 段階1 の最初の、1字ずつに割れた漢字を直す処理（`split_kanji`。Rust だけ）の置き換えと数。置き換えは
    /// `stage1.edits` にも入る。通さなかったとき（段階2 の採点がない・読みの索引がない・旧経路の関数）は `stats.unavailable` が 1
    pub split_kanji: SplitKanjiOutput,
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
    /// ただし、漢字のない所に漢字を足した変更は戻してある（`kanji_addition`。Rust だけ。理由は `KanjiAdded`）。
    /// 字数の上限か漢字を足す変更で戻った変更の、同じ行ですぐ隣（間が1字以内）に残った仮名だけの変更も戻してある
    /// （`orphan_half`。Rust だけ。理由は `PartnerReverted`）。
    /// 漢字の隣から漢字を消しただけの変更も戻してある（`kanji_deletion`。Rust だけ。理由は `KanjiDeleted`）。
    /// さらに、段階2 のモデルの採点で上げ幅が小さい行の変更も戻してある（`score_gate`。Rust だけ。理由は `LowScoreGain`）。
    /// 最後に、意図どおりの直し（`intent_fix`。Rust だけ）を当てたときは、その直しが `kept` に入り、直しに重なる段階2 の
    /// 変更は戻してある（理由は `ReplacedByIntentFix`）。
    /// 段階1 だけで動かしたときは `None`
    pub outcome: Option<Stage2Outcome>,
    /// 段階2 の変更を採点で戻す処理の数（`score_gate`）。採点できない（段階2 がない・採点のコンテキストがない）ときは `None`
    pub score_gate: Option<ScoreGateStats>,
    /// 意図どおりの直し（`intent_fix`）の記録（見つけた直す所・点数・当てたもの・飛ばした理由）。
    /// 採点できない（段階2 がない・採点のコンテキストがない）ときは `None`
    pub intent_fix: Option<IntentFixOutput>,
    /// ひらがなにする処理（`kana_style`。Rust だけ）でひらがなにした箇所（位置は、この処理に渡した文の文字の番号）。
    /// 通さなかったとき（設定でオフ・`Pipeline::proofread` でない入口）は `None`
    pub kana_style: Option<KanaStyleOutput>,
    /// アプリに見せる最終的な文。絞り込みが失敗（空・付け足しあり）なら、段階2 に渡した文（romaji 段階の出力。
    /// romaji 段階を通さないときは段階1 の出力）。段階2 がないときは、段階2 に渡すはずだった文そのもの（絞り込みは通さない）。
    /// ひらがなにする処理を通したときは、そのあとの文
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

    /// ひらがなにする処理でひらがなにした箇所（通さなかったときは空）。
    pub fn kana_style_edits(&self) -> &[nogoji_core::KanaEdit] {
        self.kana_style.as_ref().map_or(&[], |kana| kana.edits.as_slice())
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// 段階2 の生の出力を絞り込み、アプリに見せる文を決める。採点で戻す処理（`score_gate`）は通さない（`finish_scored`）。
pub fn finish(stage1_text: &str, stage2_text: &str) -> Result<(Stage2Outcome, String), ProofreadError> {
    finish_protecting(stage1_text, stage2_text, &[])
}

/// 変更 [start, end) が、範囲のどれかと重なるか、接しているか（挿入も、範囲の端なら接するとみなす）。
fn touches(start: usize, end: usize, spans: &[Span]) -> bool {
    spans.iter().any(|span| start <= span.end && span.start <= end)
}

/// `finish` に加えて、`protected`（romaji 段階が直した窓。位置は `base` の文字の番号）に重なる・接する段階2 の変更を戻す。
/// その後、漢字のない所に漢字を足した変更（`kanji_addition`）、字数の上限か漢字を足す変更で戻った変更の
/// すぐ隣に残った仮名だけの変更（`orphan_half`）、漢字の隣から漢字を消しただけの変更（`kanji_deletion`）を、
/// この順に戻す（どれも Rust だけ。`finish` も通る）。
/// 採点で戻す処理（`score_gate`）は通さない（モデルが要らない。通すのは `finish_scored`）。
///
/// romaji 段階が直した所は romaji 段階を信じる。段階2 は、直した後の文を誤りと見て書き換えることがある
/// （例: 「おくりました」→「おきました」）。窓の外で離れた所の段階2 の直しは残す。
pub fn finish_protecting(
    base: &str,
    stage2_text: &str,
    protected: &[Span],
) -> Result<(Stage2Outcome, String), ProofreadError> {
    Ok(accept(base, filter_protecting(base, stage2_text, protected)?))
}

/// `finish_protecting` の絞り込みの部分（アプリに見せる文は決めない）。
fn filter_protecting(base: &str, stage2_text: &str, protected: &[Span]) -> Result<Stage2Outcome, ProofreadError> {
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
    // ここから Python に対応する処理はない（Rust だけ）: 漢字を足す変更を戻し、次に半分だけ残った書き換えのもう半分を戻し、
    // 最後に漢字の隣から漢字を消しただけの変更を戻す。
    // 漢字を足す変更と漢字の削除の順は変えない（漢字の移動は、組の2つの半分をここで戻す。漢字の削除の守りが効くのは、
    // 漢字を足す変更が残っているときだけ）。半分を戻す処理は、漢字を足す変更を戻した後に通す（その理由 `KanjiAdded` を
    // きっかけに使う）。漢字の削除を戻す処理とは、互いに相手が戻すものを見ない（半分を戻す処理は仮名だけの変更しか戻さず、
    // `KanjiDeleted` をきっかけにしない。漢字の削除を戻す処理が戻すのは漢字だけの削除で、守りに見るのは漢字を足す変更だけ）。
    // なので順を入れ替えても戻すものは変わらないはず（試験 `orphan_half::tests` は、2つの文で両方の順を比べたもの）
    let outcome = revert_kanji_additions(base, outcome)?;
    let outcome = revert_orphan_halves(base, outcome)?;
    revert_kanji_deletions(base, outcome)
}

/// アプリに見せる文（段階2 が失敗（空・付け足しあり）なら `base`）。
fn accept(base: &str, outcome: Stage2Outcome) -> (Stage2Outcome, String) {
    let final_text = outcome.accepted_text().unwrap_or(base).to_string();
    (outcome, final_text)
}

/// 採点で戻す処理（`scorer` があるときだけ）と、その時間（ミリ秒）。
///
/// 前は、採点で何か戻したら漢字の削除を戻す処理をもう一度通していた（ほかの行の「漢字を足す変更」が削除を守っていて、
/// その行を戻したときに、削除だけが残らないように）。今は漢字を足す変更を採点の前に戻す（`kanji_addition`）ので、
/// 削除を守る変更は残っておらず、もう一度通しても何も変わらない。なので通さず、変わらないことを debug の試験で確かめる。
fn score_gate_step(
    base: &str,
    outcome: Stage2Outcome,
    scorer: Option<&mut dyn LineScorer>,
    cancel: &AtomicBool,
) -> Result<(Stage2Outcome, Option<ScoreGateStats>, Option<f64>), ProofreadError> {
    let Some(scorer) = scorer else {
        return Ok((outcome, None, None));
    };
    let started = Instant::now();
    let (outcome, stats) = revert_low_score_gains(base, outcome, scorer, cancel)?;
    debug_assert!(
        revert_kanji_deletions(base, outcome.clone()).is_ok_and(|again| again == outcome),
        "採点の後に、漢字の削除を戻す処理で戻るものが残っている"
    );
    Ok((outcome, Some(stats), Some(elapsed_ms(started))))
}

/// 採点を、もう一度使えるように借りる（`as_deref_mut` では、トレイトオブジェクトの寿命が縮まらず、後で使えない）。
fn reborrow<'a>(scorer: &'a mut Option<&mut dyn LineScorer>) -> Option<&'a mut dyn LineScorer> {
    match scorer {
        Some(scorer) => Some(&mut **scorer),
        None => None,
    }
}

/// `finish_scored` と `Pipeline::finish_stage2` の結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub outcome: Stage2Outcome,
    pub final_text: String,
    /// 採点で戻す処理の数。`scorer` を渡さなかったときは `None`
    pub score_gate: Option<ScoreGateStats>,
    /// 意図どおりの直しの記録。`Pipeline::finish_stage2` で採点できるときだけ（`finish_scored` は通さないので `None`）
    pub intent_fix: Option<IntentFixOutput>,
}

/// `finish_protecting` の後に、`scorer`（段階2 のモデルの採点）があれば、上げ幅が小さい行の段階2 の変更をすべて戻す
/// （`score_gate`。**Python に対応する処理はない（Rust だけ）**。理由は `RevertReason::LowScoreGain`）。
/// 当てるのは、絞り込み・romaji の窓・漢字を足す変更・半分だけ残った書き換え・漢字の削除で戻されずに残った変更だけ。今は試験（tests/score_gate.rs）だけが使う。
/// `Proofreader::finish_stage2`（`run_dataset` の filtered の行）は、これに意図どおりの直しを足した経路（`Pipeline::finish_stage2`）を通る。アプリの経路（`stage2_onward`）は、時間を段ごとに測るために同じ部品
/// （`filter_protecting` → `score_gate_step` → `accept`）を自分で順に呼ぶ。結果が同じことは tests/score_gate.rs で確かめる。
/// 意図どおりの直し（`intent_fix`）は通さない（形態素解析が要る。通すのはアプリの経路と `Pipeline::finish_stage2`）。
/// 取り消しは採点の前ごとに確かめる（立っていたら `ProofreadError::Cancelled`）。
pub fn finish_scored(
    base: &str,
    stage2_text: &str,
    protected: &[Span],
    scorer: Option<&mut dyn LineScorer>,
    cancel: &AtomicBool,
) -> Result<Finished, ProofreadError> {
    let outcome = filter_protecting(base, stage2_text, protected)?;
    let (outcome, score_gate, _) = score_gate_step(base, outcome, scorer, cancel)?;
    let (outcome, final_text) = accept(base, outcome);
    Ok(Finished {
        outcome,
        final_text,
        score_gate,
        intent_fix: None,
    })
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

/// 全文ローマ字の段階 → 段階1 → romaji 段階 → 段階2 → 絞り込み → 採点で戻す処理（`Proofreader::proofread` の中身）。
///
/// - 2つのローマ字の段階は `romaji.enabled` のときだけ通す。段階2 と絞り込みの基準の文は、romaji 段階の出力
///   （ローマ字の段階の直しは、絞り込みで戻されない。段階2 がそこに重なる・接する変更をしたら戻す）
/// - 全文ローマ字の段階が失敗したら（取り消しのほか）、段階を飛ばして先へ進む（`romaji_full_error` に残す）
/// - 段階2 のモデルがなければ、段階2 と絞り込みは通さない（romaji 段階は通す。`final_text` は romaji 段階の出力）
/// - 段階2 のモデルが採点できれば（`TextGenerator::line_scorer`）、絞り込みの後に採点で戻す処理を通す（`score_gate`）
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
/// ひらがなにする処理は通さない（通すのは `Pipeline::proofread`）。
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
    let off = KanaStyleSettings { enabled: false };
    proofread_stages(zenz, analyzer, generator, text, settings, romaji, off, None, cancel)
}

/// すべての段を通す本体。`kana_style.enabled` なら、最後にひらがなにする処理を通す（`Pipeline::proofread`）。
/// 1字ずつに割れた漢字を直す処理は、`split_index` と段階2 のモデルの採点があるときだけ通す。
#[allow(clippy::too_many_arguments)]
fn proofread_stages<M, A, G>(
    zenz: &mut M,
    analyzer: &A,
    mut generator: Option<&mut G>,
    text: &str,
    settings: &Stage1Settings,
    romaji: RomajiInputs,
    kana_style: KanaStyleSettings,
    split_index: Option<&KanjiReadingIndex>,
    cancel: &AtomicBool,
) -> Result<ProofreadResult, ProofreadError>
where
    M: KanaKanjiModel,
    A: Analyzer,
    G: TextGenerator,
{
    let started = Instant::now();
    // 判定役は段階2 のモデルの採点を使う（段階2 がなければ通さない）。借りるのは段階1 までのあいだだけ
    // （段階2 の後の採点で戻す処理は、生成の後でもう一度借りる）
    let scorer = generator.as_deref_mut().and_then(TextGenerator::line_scorer);
    let scoring = Scoring { scorer, split_index };
    let first = first_stages(zenz, analyzer, text, settings, romaji, scoring, cancel)?;
    let protected = protected_windows(&first);
    let mut timings = first.timings;
    let base = first
        .fixed
        .as_ref()
        .map_or(first.stage1.text.clone(), |r| r.text.clone());
    let later = stage2_or_base(generator, analyzer, base, &protected, cancel, &mut timings)?;
    let (final_text, kana_style) = kana_style_step(analyzer, later.final_text, kana_style, cancel, &mut timings)?;
    // 全体の時間は、各段の和ではなく、入口から出口までを測ったもの（段のあいだの処理も含む）
    timings.total_ms = elapsed_ms(started);
    Ok(ProofreadResult {
        stage1: first.stage1,
        split_kanji: first.split_kanji,
        romaji_full: first.full,
        romaji_full_error: first.full_error,
        romaji_judge_failed: first.judge_failed,
        romaji: first.fixed,
        stage2: later.stage2,
        outcome: later.outcome,
        score_gate: later.score_gate,
        intent_fix: later.intent_fix,
        kana_style,
        final_text,
        timings,
    })
}

/// 段階2 → 絞り込み → 採点で戻す処理 → 意図どおりの直し。段階2 がなければ、段階2 に渡すはずだった文 `base` をそのまま見せる
/// （段階2 から後の結果はどれも `None`）。
fn stage2_or_base<G: TextGenerator, A: Analyzer>(
    generator: Option<&mut G>,
    analyzer: &A,
    base: String,
    protected: &[Span],
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<Stage2Onward, ProofreadError> {
    let Some(generator) = generator else {
        return Ok(Stage2Onward {
            stage2: None,
            outcome: None,
            score_gate: None,
            intent_fix: None,
            final_text: base,
        });
    };
    stage2_onward(generator, analyzer, &base, protected, cancel, timings)
}

/// ここから Python に対応する処理はない（Rust だけ）: ほかの段がすべて終わった文 `final_text` を、最後にひらがなにする
/// （`settings.enabled` のときだけ。時間は `timings.kana_style_ms` に入れる）。
fn kana_style_step<A: Analyzer>(
    analyzer: &A,
    final_text: String,
    settings: KanaStyleSettings,
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<(String, Option<KanaStyleOutput>), ProofreadError> {
    if !settings.enabled {
        return Ok((final_text, None));
    }
    check_cancel(cancel)?;
    let started = Instant::now();
    let (text, output) = run_kana_style(analyzer, &final_text);
    timings.kana_style_ms = Some(elapsed_ms(started));
    Ok((text, Some(output)))
}

/// 段階2 から後（段階2 → 絞り込み → 採点で戻す処理 → 意図どおりの直し）の結果。
struct Stage2Onward {
    stage2: Option<Stage2Output>,
    outcome: Option<Stage2Outcome>,
    score_gate: Option<ScoreGateStats>,
    intent_fix: Option<IntentFixOutput>,
    final_text: String,
}

/// 段階2 → 絞り込み → 採点で戻す処理 → 意図どおりの直しを通し、それぞれの時間を `timings` に入れる。
fn stage2_onward<G: TextGenerator, A: Analyzer>(
    generator: &mut G,
    analyzer: &A,
    base: &str,
    protected: &[Span],
    cancel: &AtomicBool,
    timings: &mut Timings,
) -> Result<Stage2Onward, ProofreadError> {
    let started = Instant::now();
    let stage2 = run_stage2(generator, base, STAGE2_SPLIT, cancel)?;
    timings.stage2_ms = elapsed_ms(started);
    let started = Instant::now();
    let outcome = filter_protecting(base, &stage2.text, protected)?;
    timings.filter_ms = elapsed_ms(started);
    // ここから Python に対応する処理はない（Rust だけ）: 段階2 が書き換えた行のうち、採点の上げ幅が小さい行を戻す。
    // 段階2 を通すときはいつも通す（採点のコンテキストは段階2 のモデルを読み込めば作る。作れなければ通さない）
    let mut scorer = generator.line_scorer();
    let (outcome, score_gate, gate_ms) = score_gate_step(base, outcome, reborrow(&mut scorer), cancel)?;
    timings.score_gate_ms = gate_ms;
    // 意図どおりの直しも、採点で戻す処理と同じ採点のコンテキストを使う（なければ通さない）
    let (outcome, intent_fix, fix_ms) = intent_fix_step(base, outcome, protected, analyzer, scorer, cancel)?;
    timings.intent_fix_ms = fix_ms;
    let (outcome, final_text) = accept(base, outcome);
    Ok(Stage2Onward {
        stage2: Some(stage2),
        outcome: Some(outcome),
        score_gate,
        intent_fix,
        final_text,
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
    /// 最後にひらがなにする処理を通すか。既定は通す
    kana_style: KanaStyleSettings,
    /// 1字ずつに割れた漢字を直す処理の読みの索引（`set_split_kanji_index`）。既定はなし（その処理を通さない）
    split_index: Option<KanjiReadingIndex>,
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
            kana_style: KanaStyleSettings::default(),
            split_index: None,
        }
    }

    /// 1字ずつに割れた漢字を直す処理（段階1 の最初）の読みの索引を入れる。次の呼び出しから効く。
    /// その処理を通すのは、索引があり、段階2 のモデルが採点できるときだけ。
    pub fn set_split_kanji_index(&mut self, index: KanjiReadingIndex) {
        self.split_index = Some(index);
    }

    pub fn has_split_kanji_index(&self) -> bool {
        self.split_index.is_some()
    }

    pub fn kana_style_settings(&self) -> KanaStyleSettings {
        self.kana_style
    }

    /// 最後にひらがなにする処理を通すかを変える。次の呼び出しから効く。
    pub fn set_kana_style_settings(&mut self, kana_style: KanaStyleSettings) {
        self.kana_style = kana_style;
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

    /// 全文ローマ字の段階 → 段階1（最初に、1字ずつに割れた漢字を直す処理。索引と採点があるとき）→ romaji 段階 → 段階2
    /// → 絞り込み → 採点で戻す処理 → 意図どおりの直し（段階2 がなければ段階2 から後を飛ばす）→ ひらがなにする処理（設定でオンのとき）。
    pub fn proofread(&mut self, text: &str, cancel: &AtomicBool) -> Result<ProofreadResult, ProofreadError> {
        let settings = self.settings;
        let romaji = RomajiInputs {
            settings: self.romaji,
            user_words: Some(&self.user_words),
        };
        proofread_stages(
            &mut self.zenz,
            &self.analyzer,
            self.generator.as_mut(),
            text,
            &settings,
            romaji,
            self.kana_style,
            self.split_index.as_ref(),
            cancel,
        )
    }

    /// romaji 段階だけ（段階1 を通さない。突き合わせ・調査用）。`threshold` は採用する余裕の下限。
    pub fn romaji(&mut self, text: &str, threshold: f64, cancel: &AtomicBool) -> Result<RomajiOutput, ProofreadError> {
        run_romaji(&mut self.zenz, &self.analyzer, text, threshold, cancel)
    }

    /// 全文ローマ字の段階だけ（段階1 も romaji 段階も通さない。Python の試作との突き合わせ用）。今の利用者の語を使う。
    /// 母音のひらがなの直前にある 1 字だけの `n`（「nえ」など）は、この段階では直さない（romaji 段階が「ん」と「ね」などを比べる）。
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

    /// 段階2 の生の出力 `stage2_text`（`base` を段階2 に渡したもの）を、アプリと同じく絞り込み、採点で戻し、
    /// 意図どおりの直しを通す（`finish_scored` に意図どおりの直しを足したもの。romaji の窓はない）。
    /// 採点できないときは、採点で戻す処理も意図どおりの直しも通さない（`score_gate` と `intent_fix` が `None`）。
    /// `run_dataset` の filtered の行が、アプリと同じ処理を通るように使う。
    pub fn finish_stage2(
        &mut self,
        base: &str,
        stage2_text: &str,
        cancel: &AtomicBool,
    ) -> Result<Finished, ProofreadError> {
        let mut scorer = self.generator.as_mut().and_then(TextGenerator::line_scorer);
        let outcome = filter_protecting(base, stage2_text, &[])?;
        let (outcome, score_gate, _) = score_gate_step(base, outcome, reborrow(&mut scorer), cancel)?;
        let (outcome, intent_fix, _) = intent_fix_step(base, outcome, &[], &self.analyzer, scorer, cancel)?;
        let (outcome, final_text) = accept(base, outcome);
        Ok(Finished {
            outcome,
            final_text,
            score_gate,
            intent_fix,
        })
    }

    /// 意図どおりの直しだけ（Python の試作との突き合わせ用）。`outcome` は `base` を段階2 に渡して絞り込んだ結果、
    /// `protected` は romaji 段階が直した窓。採点できない（段階2 のモデルがない・採点のコンテキストがない）ときは `Ok(None)`。
    pub fn intent_fix(
        &mut self,
        base: &str,
        outcome: Stage2Outcome,
        protected: &[Span],
        cancel: &AtomicBool,
    ) -> Result<Option<(Stage2Outcome, IntentFixOutput)>, ProofreadError> {
        let Some(scorer) = self.generator.as_mut().and_then(TextGenerator::line_scorer) else {
            return Ok(None);
        };
        apply_intent_fix(base, outcome, protected, &self.analyzer, scorer, cancel).map(Some)
    }

    /// 段階2 だけ（行ごと）。段階2 がなければ `ProofreadError::Stage2Disabled`。
    pub fn stage2(&mut self, text: &str, cancel: &AtomicBool) -> Result<Stage2Output, ProofreadError> {
        let generator = self.generator.as_mut().ok_or(ProofreadError::Stage2Disabled)?;
        run_stage2(generator, text, STAGE2_SPLIT, cancel)
    }
}
