//! 全文ローマ字の段階の「判定役」（Python の `romaji_full_judge.judge_records`。規則は Python と同じにする）。
//!
//! zenz は英語を判定できないので、英語の文が壊れることがある（I made some tea → Iまで染めてあ）。そこで段階2 の
//! Sarashina で、並びを当てた行と戻した行の対数確率を比べ、当てた行のほうが不自然なら、その並びを戻す。
//!
//! 判定の契約（Python のモジュールの説明の番号と同じ）:
//! 1. 判定するのは当てた並び（chosen のある記録）だけ。ほかの記録には何も足さない
//! 2. 並びの行 = 元の文の orig_start より前の改行の数の行（置き換えは改行を増減しない）
//! 3. leave-one-out: after = 当てた並び全部を当てた文の行、before = その並びだけを外して残りを当てた文の行
//! 4. 行の点数 = BOS に続く行のトークンの対数確率の合計（文の終わりの印は含めない）。同じ行は1回だけ採点する
//! 5. veto の式: after < before − delta（丸める前の値。既定 delta 2.0、合計）
//! 6. 採点できない行（空か半角空白だけ・長すぎる・採点の失敗すべて）は点数なし → verdict "unscored" で変換は残す。
//!    記録が文と合わないときは、judge を付けずに入力の写しを返す（出力は fixer の出力のまま）
//! 7. 判定した記録に judge = {before, after, diff, verdict} を付ける（小数3桁に丸める。点数なしの側と diff は null）。
//!    veto の記録は chosen を None、reason を "judge-veto" にする（best・margin は残す）
//! 8. veto の後、守りの記録（guard）で、同じ行に守りでない当てた並びが残っていないものは、chosen を None・reason を
//!    "english-context"・verdict を "released" にする（fix() の守りと同じ）
//! 9. 文が `MAX_JUDGE_CHARS`（5000 字。文字の数）より長いときは判定しない。judge を付けず、8 も行わずに入力の写しを
//!    返す（出力は fixer の出力のまま）
//! 10. 1文の採点の呼び出しは `MAX_JUDGE_CALLS`（32）回まで。並びは記録の順に、並びごとに before の行 → after の行の
//!     順に採点する。数えるのは scorer を実際に呼んだ回（失敗も数える）だけで、覚えた行と空の行は数えない。
//!     33 回目の呼び出しが要るところで採点をやめ、その並びと後の並びはすべて点数なし（verdict "unscored"、変換は残す）。
//!     やめた並びで先に採点できた側の点数は残す。後の並びは、覚えた行でも点数なしにする
//!
//! 取り消しは採点の前後で確かめ、立っていたら `RomajiFullError::Cancelled` を返す（採点の失敗とは分ける）。

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::Span;
use serde::Serialize;

use super::chars::to_chars;
use super::error::RomajiFullError;
use super::judge_apply::{apply_records_with_windows, line_number, run_pairs};
use super::record::{RomajiFullOutput, RunRecord};
use crate::error::ModelError;
use crate::romaji::round3;

/// veto の幅（Python の `DEFAULT_DELTA`。v22 の dev で決めた）
pub const DEFAULT_DELTA: f64 = 2.0;
/// veto した記録の理由
pub const VETO_REASON: &str = "judge-veto";
/// 守りを戻した記録の理由（fix() の守りと同じ）
pub const GUARD_REASON: &str = "english-context";
/// 判定する文の長さの上限（字数。契約 9）。アプリの全選択の上限（`MAX_SELECT_ALL_CHARS`）と同じ
pub const MAX_JUDGE_CHARS: usize = 5_000;
/// 1文あたりの採点の呼び出しの上限（契約 10。dev の最大は 10 回）
pub const MAX_JUDGE_CALLS: usize = 32;

/// 行の対数確率。`log_prob` は行のトークンの合計、`end_log_prob` は行の後に文の終わりの印が来る対数確率。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineScore {
    pub log_prob: f64,
    pub tokens: usize,
    pub chars: usize,
    pub end_log_prob: f64,
}

/// 点数の測り方（Python の norm）。本番は `Total`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Norm {
    #[default]
    Total,
    /// 1トークンあたり
    Token,
    /// 1字あたり
    Char,
    /// 合計 + 文の終わりの印
    TotalEnd,
}

impl Norm {
    pub fn as_str(self) -> &'static str {
        match self {
            Norm::Total => "total",
            Norm::Token => "token",
            Norm::Char => "char",
            Norm::TotalEnd => "total-end",
        }
    }
}

impl LineScore {
    pub fn value(&self, norm: Norm) -> f64 {
        match norm {
            Norm::Total => self.log_prob,
            Norm::Token => self.log_prob / self.tokens.max(1) as f64,
            Norm::Char => self.log_prob / self.chars.max(1) as f64,
            Norm::TotalEnd => self.log_prob + self.end_log_prob,
        }
    }
}

/// 前の行の作り方（Python の mode）。本番は `LeaveOneOut`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// 元の文に、その並びだけを当てた行 vs 元の文の行
    Isolated,
    #[default]
    LeaveOneOut,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Isolated => "isolated",
            Mode::LeaveOneOut => "leave-one-out",
        }
    }
}

/// veto の決まり（Python の `JudgeRule`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JudgeRule {
    pub delta: f64,
    pub norm: Norm,
}

impl Default for JudgeRule {
    fn default() -> Self {
        Self {
            delta: DEFAULT_DELTA,
            norm: Norm::Total,
        }
    }
}

impl JudgeRule {
    pub fn rejects(&self, before: &LineScore, after: &LineScore) -> bool {
        after.value(self.norm) < before.value(self.norm) - self.delta
    }
}

/// 行の自然さを採点するもの（段階2 の Sarashina）。読めない行（長すぎる・空）や失敗は `Err`（点数なしになる）。
pub trait LineScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError>;
}

/// 判定の結果（記録の judge の verdict）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Keep,
    Veto,
    Unscored,
    /// veto の後、行に変換が残らないので戻した守り
    Released,
}

/// 記録の judge（Python と同じ鍵）。before・after は合計の対数確率、diff = after − before（どれも小数3桁）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct JudgeRecord {
    pub before: Option<f64>,
    pub after: Option<f64>,
    pub diff: Option<f64>,
    pub verdict: Verdict,
}

/// 判定つきの記録と、採点の呼び出しの数。
#[derive(Debug, Clone, PartialEq)]
pub struct Judged {
    pub records: Vec<RunRecord>,
    pub calls: usize,
}

/// 同じ行を1回だけ採点する（点数なしも覚える）。呼び出しは `MAX_JUDGE_CALLS` 回まで（契約 10）。
struct LineCache<'s> {
    scorer: &'s mut dyn LineScorer,
    cancel: &'s AtomicBool,
    scores: HashMap<String, Option<LineScore>>,
    calls: usize,
    /// 上限を超える呼び出しが要った（この後はどの行も点数なし）
    exhausted: bool,
}

impl LineCache<'_> {
    fn cancelled(&self) -> Result<(), RomajiFullError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(RomajiFullError::Cancelled);
        }
        Ok(())
    }

    fn score(&mut self, line: &str) -> Result<Option<LineScore>, RomajiFullError> {
        if self.exhausted {
            return Ok(None);
        }
        if let Some(&known) = self.scores.get(line) {
            return Ok(known);
        }
        let blank = line.trim_matches(' ').is_empty();
        if !blank && self.calls >= MAX_JUDGE_CALLS {
            self.exhausted = true;
            return Ok(None);
        }
        let found = if blank {
            None
        } else {
            self.cancelled()?;
            self.calls += 1;
            // 判定役が壊れても変換は止めない（長すぎる行・モデルの失敗。契約 6）
            let found = self.scorer.score_line(line).ok();
            self.cancelled()?;
            found
        };
        self.scores.insert(line.to_string(), found);
        Ok(found)
    }
}

/// fixer の記録に判定役の結果を付けた写し（契約はモジュールの説明）。入力の記録は変えない。
pub fn judge_records(
    text: &str,
    records: &[RunRecord],
    scorer: &mut dyn LineScorer,
    rule: &JudgeRule,
    mode: Mode,
    cancel: &AtomicBool,
) -> Result<Judged, RomajiFullError> {
    let unjudged = || Judged {
        records: records.to_vec(),
        calls: 0,
    };
    if text.chars().count() > MAX_JUDGE_CHARS {
        return Ok(unjudged()); // 長すぎる文（契約 9）
    }
    let Ok(pairs) = run_pairs(text, records, mode) else {
        return Ok(unjudged()); // 記録が文と合わない（契約 6）
    };
    let mut cache = LineCache {
        scorer,
        cancel,
        scores: HashMap::new(),
        calls: 0,
        exhausted: false,
    };
    let mut adjusted = records.to_vec();
    for pair in pairs {
        let before = cache.score(&pair.before)?;
        let after = cache.score(&pair.after)?;
        adjusted[pair.index] = with_verdict(&adjusted[pair.index], before, after, rule);
    }
    Ok(Judged {
        records: release_guards(text, adjusted),
        calls: cache.calls,
    })
}

/// 記録1つに判定を付けた写し。veto なら並びを戻す。
fn with_verdict(
    record: &RunRecord,
    before: Option<LineScore>,
    after: Option<LineScore>,
    rule: &JudgeRule,
) -> RunRecord {
    let scored = before.zip(after);
    let vetoed = scored.is_some_and(|(before, after)| rule.rejects(&before, &after));
    let gain = scored.map(|(before, after)| after.log_prob - before.log_prob);
    let verdict = match (vetoed, gain) {
        (true, _) => Verdict::Veto,
        (false, None) => Verdict::Unscored,
        (false, Some(_)) => Verdict::Keep,
    };
    let mut judged = record.clone();
    judged.judge = Some(JudgeRecord {
        before: before.map(|score| round3(score.log_prob)),
        after: after.map(|score| round3(score.log_prob)),
        diff: gain.map(round3),
        verdict,
    });
    if vetoed {
        judged.chosen = None;
        judged.reason = Some(VETO_REASON.to_string());
    }
    judged
}

/// 守りの記録（guard）は、同じ行に守りでない当てた並びが残っているときだけ当てる（契約 8。fix() と同じ）。
fn release_guards(text: &str, records: Vec<RunRecord>) -> Vec<RunRecord> {
    let chars = to_chars(text);
    let guarded = |r: &RunRecord| r.guard == Some(true);
    let converted: BTreeSet<usize> = records
        .iter()
        .filter(|r| r.chosen.is_some() && !guarded(r))
        .map(|r| line_number(&chars, r.orig_start))
        .collect();
    records
        .into_iter()
        .map(|mut r| {
            if r.chosen.is_some() && guarded(&r) && !converted.contains(&line_number(&chars, r.orig_start)) {
                r.chosen = None;
                r.reason = Some(GUARD_REASON.to_string());
                if let Some(judge) = r.judge.as_mut() {
                    judge.verdict = Verdict::Released;
                }
            }
            r
        })
        .collect()
}

/// 判定役を通した全文ローマ字の段階の出力。
#[derive(Debug, Clone, PartialEq)]
pub struct JudgedOutput {
    /// 判定つきの記録と、残った並びから作り直した文（記録が文と合わないときは fixer の文のまま）
    pub output: RomajiFullOutput,
    /// `output.text` の中で、直した並びの範囲（段階2 から守る。veto・戻した守りの並びは含まない）
    pub windows: Vec<Span>,
    /// 採点の呼び出しの数
    pub calls: usize,
}

impl JudgedOutput {
    /// 判定役が実際に通ったか: 採点を1回でも呼んだか、judge を付けた記録があるか。長すぎる文（契約 9）・記録が文と
    /// 合わない（契約 6）・当てた並びがないときは通っていない（ログの judge_ms を `-` にする）。
    pub fn judged(&self) -> bool {
        self.calls > 0 || self.output.records.iter().any(|r| r.judge.is_some())
    }
}

/// fixer の出力に、本番の決まり（delta 2・合計・leave-one-out）で判定役を通す（Python の `romaji_full_eval.judge_row`）。
pub fn judge_output(
    source: &str,
    fixed: &RomajiFullOutput,
    scorer: &mut dyn LineScorer,
    cancel: &AtomicBool,
) -> Result<JudgedOutput, RomajiFullError> {
    let judged = judge_records(
        source,
        &fixed.records,
        scorer,
        &JudgeRule::default(),
        Mode::default(),
        cancel,
    )?;
    let (text, windows) = apply_records_with_windows(source, &judged.records)
        .unwrap_or_else(|_mismatch| (fixed.text.clone(), fixed.output_windows()));
    Ok(JudgedOutput {
        output: RomajiFullOutput {
            text,
            records: judged.records,
        },
        windows,
        calls: judged.calls,
    })
}

/// 記録の verdict の数（記録に残すため。文は含まない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct VerdictCounts {
    pub keep: usize,
    pub veto: usize,
    pub unscored: usize,
    pub released: usize,
}

impl VerdictCounts {
    pub fn of(records: &[RunRecord]) -> Self {
        records
            .iter()
            .filter_map(|r| r.judge.as_ref())
            .fold(Self::default(), |counts, judge| match judge.verdict {
                Verdict::Keep => Self {
                    keep: counts.keep + 1,
                    ..counts
                },
                Verdict::Veto => Self {
                    veto: counts.veto + 1,
                    ..counts
                },
                Verdict::Unscored => Self {
                    unscored: counts.unscored + 1,
                    ..counts
                },
                Verdict::Released => Self {
                    released: counts.released + 1,
                    ..counts
                },
            })
    }
}

#[cfg(test)]
mod tests;
