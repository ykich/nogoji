//! 意図どおりの直し: 段階2 とその絞り込み（採点で戻す処理 `score_gate` まで）の後に、仮名1字の打ち間違いを、意図した仮名に
//! 直す（例: 「プリンチ」→「プリント」、「メールそ」→「メールを」）。**Python に対応する処理は本番にはない（Rust だけ）**。
//! 中身は、dev のデータで測った Python の試作（2026-12-01。決めたのは Q125）と同じ。試作と違うのは、行ごとに通すことと、
//! 守る範囲を直さないこと（下）。
//!
//! 流れ（段階2 に送る行ごと。行は `score_gate` と同じ、行頭・行末の空白と改行を含まない行）:
//! 1. 行から、打ち間違いを探す（`detect`）。片仮名の語（辞書にない語）と、名詞の後ろの助詞
//! 2. 守る範囲（コード・URL（`protected_spans`）と、romaji 段階が直した窓）に触れる直す所は外す（`blocked`）
//! 3. 残りの直す所ごとに、段階2 のモデルで行を3つ採点する
//!    - `lp_cand`: 直した行（その行の段階2 の残した変更のうち、直す所に重なるものは外し、ほかは当てる）
//!    - `lp_base`: 打ち間違いのまま、同じ変更を当てた行
//!    - `lp_cur`: 今の出力の行（その行の残した変更をすべて当てた行）
//! 4. 決まり（`accepts`）を満たすもののうち `lp_cand` がいちばん大きいもの（同じなら先のもの）を、1行に1つだけ当てる
//!
//! 当てた直しは `outcome.kept` に入る（位置の順）。直す所に重なる段階2 の変更は `reverted` に
//! `RevertReason::ReplacedByIntentFix` で移す。`apply_edits(base, kept) == outcome.text` は前後とも成り立つ。
//! 通すのは、絞り込みが選り分けた（`Filtered`）結果で、その式が成り立つときだけ（ほかは飛ばして理由を残す）。
//! 1つの行に収まらない段階2 の変更がある行は飛ばす（`unscorable_line`）。
//! 取り消しは、怪しい語ごと・助詞の窓ごとと、採点の前ごとに確かめる。

mod candidates;
mod detect;
mod ime;
mod lines;
mod score;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_lines;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_core::{apply_edits, Edit, ReadingError, Span, Stage2Outcome, Stage2Status};
use serde::Serialize;

pub use candidates::Cause;
pub use detect::{Proposal, ProposalKind};

use crate::error::ProofreadError;
use crate::romaji_full::LineScorer;
use crate::stage1::Analyzer;

/// 片仮名の語を直すのに要る、上げ幅（`lp_cand - lp_base`）の下限（ちょうどの値は直す）。
/// dev のデータで測った Python の試作（2026-12-01）の値。決めたのは Q125。
pub const KATAKANA_MIN_GAIN: f64 = 15.0;
/// 助詞を直すのに要る、上げ幅（`lp_cand - lp_base`）の下限（ちょうどの値は直す）。
/// dev のデータで測った Python の試作（2026-12-01）の値。決めたのは Q125。
pub const PARTICLE_MIN_GAIN: f64 = 8.0;
/// 直した行が、今の出力の行に負けてよい幅（`lp_cand - lp_cur` の下限。ちょうどの値は直す）。
/// dev のデータで測った Python の試作（2026-12-01）の値。決めたのは Q125。
pub const MIN_VS_CURRENT: f64 = -3.0;
/// 1行で採点する直す所の数の上限（守る範囲で外したものは数えない）。これより多い行は1つも採点しない
/// （`LineSkipReason::TooMany`）。dev のデータで測った Python の試作（2026-12-01）では、1文の最大は 12 個だった。
/// 決めたのは Q125。
pub const MAX_PROPOSALS: usize = 16;

/// 直す所を採点せずに外した理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocked {
    /// 守る範囲（コード・URL か、romaji 段階が直した窓）に重なるか接する
    Protected,
}

/// 直す所1つと、その3つの行の点数（採点しなかった・できなかったときは `None`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScoredProposal {
    /// 位置は段階2 に渡した文の文字の番号
    #[serde(flatten)]
    pub proposal: Proposal,
    pub lp_cand: Option<f64>,
    pub lp_base: Option<f64>,
    pub lp_cur: Option<f64>,
    /// 採点せずに外した理由（外していなければ `None`）。外したものは当てない
    pub blocked: Option<Blocked>,
}

/// この処理を文ごと飛ばした理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentFixSkip {
    /// 絞り込みが選り分けた結果でない（空・付け足しあり）
    NotFiltered,
    /// 残した変更を `base` に当てた文が、出力と合わない
    Inconsistent,
    /// 解析器が辞書形を求められない（`Analyzer::tokenize_detailed` が `None`。偽の解析器など）
    NotImplemented,
}

impl IntentFixSkip {
    /// 記録の名前（JSON と同じ）。
    pub fn as_str(self) -> &'static str {
        match self {
            IntentFixSkip::NotFiltered => "not_filtered",
            IntentFixSkip::Inconsistent => "inconsistent",
            IntentFixSkip::NotImplemented => "not_implemented",
        }
    }
}

/// 行を飛ばした理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineSkipReason {
    /// 1つの行に収まらない段階2 の変更（改行を足す変更を含む）が触れる
    UnscorableLine,
    /// 直す所が `MAX_PROPOSALS` より多い（採点しない）
    TooMany,
    /// 形態素解析に失敗した
    AnalysisError,
}

impl LineSkipReason {
    /// 記録の名前（JSON と同じ）。
    pub fn as_str(self) -> &'static str {
        match self {
            LineSkipReason::UnscorableLine => "unscorable_line",
            LineSkipReason::TooMany => "too_many",
            LineSkipReason::AnalysisError => "analysis_error",
        }
    }
}

/// 飛ばした行（`line` は段階2 に送る行の番号。0 から）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LineSkip {
    pub line: usize,
    pub reason: LineSkipReason,
}

/// この処理の記録（`run_dataset` の行の `intent_fix`）。
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct IntentFixOutput {
    /// 見つけた直す所すべて（守る範囲で外したもの・決まりで外すものも）。行の順、行の中は片仮名の語をすべて、その後に助詞をすべて
    pub proposals: Vec<ScoredProposal>,
    /// 当てた直す所（`proposals` の番号。1行に1つまで、行の順）
    pub chosen: Vec<usize>,
    /// 文ごと飛ばした理由
    pub skipped: Option<IntentFixSkip>,
    /// 飛ばした行
    pub line_skips: Vec<LineSkip>,
    /// 採点の想定外の失敗（長すぎる・空の行のほか。llama.cpp の評価の失敗、有限でない点数など）。その直す所は当てない
    pub failed_scores: usize,
    /// 採点を呼んだ回数（同じ行は1回だけ採点する。記録には書き出さない）
    #[serde(skip)]
    pub score_calls: usize,
}

fn skipped(outcome: Stage2Outcome, reason: IntentFixSkip) -> (Stage2Outcome, IntentFixOutput) {
    let output = IntentFixOutput {
        skipped: Some(reason),
        ..IntentFixOutput::default()
    };
    (outcome, output)
}

/// 残した変更を `base` に当てた文が、`outcome.text` と同じか。
fn is_consistent(base: &str, outcome: &Stage2Outcome) -> bool {
    let edits: Vec<Edit> = outcome
        .kept
        .iter()
        .map(|edit| Edit::new(edit.start, edit.end, edit.after.clone()))
        .collect();
    apply_edits(base, &edits).is_ok_and(|text| text == outcome.text)
}

/// 文 `text` 全体の直す所（行に分けない・守る範囲も見ない。Python の試作の `proposals` との突き合わせ用）。
/// 辞書形を求められない解析器ではエラー。
pub fn find_proposals<A: Analyzer + ?Sized>(analyzer: &A, text: &str) -> Result<Vec<Proposal>, ReadingError> {
    let never = AtomicBool::new(false);
    match detect::proposals(&mut detect::Tokens::new(analyzer, &never), text) {
        Ok(found) => Ok(found),
        Err(detect::DetectError::Analysis(error)) => Err(error),
        Err(_) => Err(ReadingError::new("この解析器は辞書形を求められない")),
    }
}

/// 打った平仮名 `hira` → 打ち間違い1つで打てた、意図した平仮名と起き方（Python の試作の `candidates` との突き合わせ用）。
pub fn typo_candidates(hira: &str) -> Vec<(String, Cause)> {
    candidates::candidates(hira)
}

/// 絞り込みの結果 `outcome`（`base` を段階2 に渡したもの）に、意図どおりの直しを1行に1つまで当てる。
/// `protected` は romaji 段階が直した窓（位置は `base` の文字の番号）。コード・URL の範囲はここで求める。
/// 取り消しは、見つける途中と採点の前ごとに確かめる（立っていたら `ProofreadError::Cancelled`）。
pub fn apply_intent_fix<A: Analyzer + ?Sized>(
    base: &str,
    outcome: Stage2Outcome,
    protected: &[Span],
    analyzer: &A,
    scorer: &mut dyn LineScorer,
    cancel: &AtomicBool,
) -> Result<(Stage2Outcome, IntentFixOutput), ProofreadError> {
    if outcome.status != Stage2Status::Filtered {
        return Ok(skipped(outcome, IntentFixSkip::NotFiltered));
    }
    if !is_consistent(base, &outcome) {
        return Ok(skipped(outcome, IntentFixSkip::Inconsistent));
    }
    lines::run(base, outcome, protected, analyzer, scorer, cancel)
}

/// パイプラインの段: `scorer` があるときだけ通し、記録とその時間（ミリ秒）も返す。
pub(crate) fn run_step<A: Analyzer + ?Sized>(
    base: &str,
    outcome: Stage2Outcome,
    protected: &[Span],
    analyzer: &A,
    scorer: Option<&mut dyn LineScorer>,
    cancel: &AtomicBool,
) -> Result<(Stage2Outcome, Option<IntentFixOutput>, Option<f64>), ProofreadError> {
    let Some(scorer) = scorer else {
        return Ok((outcome, None, None));
    };
    let started = Instant::now();
    let (outcome, output) = apply_intent_fix(base, outcome, protected, analyzer, scorer, cancel)?;
    Ok((outcome, Some(output), Some(started.elapsed().as_secs_f64() * 1000.0)))
}
