//! 段階2 に送る行ごとに、直す所を見つけ、守る範囲のものを外し、採点し、1つまで選ぶ。
//!
//! 行は `score_gate` と同じ（`sent_lines`。行頭・行末の空白と改行を含まない）。行に収まらない段階2 の変更がある行は飛ばす
//! （`group_by_line` の「採点できない行」と同じ見方）。見つけるのも採点するのも行の文だけで、位置は行の上で数え、
//! 記録と直しには行の始まりを足した位置（段階2 に渡した文の上）を使う。

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use nogoji_core::{apply_edits, protected_spans, KeptEdit, Span, Stage2Outcome};

use super::detect::{self, DetectError, Proposal, Tokens};
use super::score::{choose, replace, to_edits, LineScores};
use super::{
    skipped, Blocked, IntentFixOutput, IntentFixSkip, LineSkip, LineSkipReason, ScoredProposal, MAX_PROPOSALS,
};
use crate::error::ProofreadError;
use crate::romaji_full::LineScorer;
use crate::score_gate::{group_by_line, sent_lines, Line};
use crate::stage1::Analyzer;

/// 直す所 [start, end) が、範囲のどれかと重なるか、接しているか（パイプラインの romaji の窓の見方と同じ）。
fn touches(start: usize, end: usize, spans: &[Span]) -> bool {
    spans.iter().any(|span| start <= span.end && span.start <= end)
}

/// 行の段階2 の残した変更（位置は行の上）。
fn local_kept(kept: &[KeptEdit], members: &[usize], line: &Line) -> Vec<KeptEdit> {
    members
        .iter()
        .map(|&index| {
            let edit = &kept[index];
            KeptEdit {
                start: edit.start - line.start,
                end: edit.end - line.start,
                before: edit.before.clone(),
                after: edit.after.clone(),
            }
        })
        .collect()
}

/// 行の上の直す所を、段階2 に渡した文の上に移す。
fn shifted(proposal: Proposal, offset: usize) -> Proposal {
    Proposal {
        start: proposal.start + offset,
        end: proposal.end + offset,
        ..proposal
    }
}

fn unscored(proposal: Proposal, blocked: Option<Blocked>) -> ScoredProposal {
    ScoredProposal {
        proposal,
        lp_cand: None,
        lp_base: None,
        lp_cur: None,
        blocked,
    }
}

/// 行を見るのをやめた理由。
enum Stop {
    /// 解析器が辞書形を求められない（文ごと飛ばす）
    NotImplemented,
    /// 取り消し・当てられない変更など（そのまま返す）
    Failed(ProofreadError),
}

impl From<DetectError> for Stop {
    fn from(error: DetectError) -> Self {
        match error {
            DetectError::NotImplemented => Stop::NotImplemented,
            DetectError::Cancelled => Stop::Failed(ProofreadError::Cancelled),
            DetectError::Analysis(error) => Stop::Failed(ProofreadError::Reading(error)),
        }
    }
}

impl From<ProofreadError> for Stop {
    fn from(error: ProofreadError) -> Self {
        Stop::Failed(error)
    }
}

/// 1行の結果: 直す所（位置は段階2 に渡した文の上）と、当てるものの番号（その行の直す所の中の番号）か、飛ばした理由。
struct LineResult {
    proposals: Vec<ScoredProposal>,
    chosen: Option<usize>,
    skip: Option<LineSkipReason>,
}

/// 行ごとの処理に共通して使うもの。
struct Walk<'a, 'b, A: Analyzer + ?Sized> {
    kept: &'b [KeptEdit],
    protected: Vec<Span>,
    tokens: Tokens<'a, A>,
    scores: LineScores<'a>,
}

impl<A: Analyzer + ?Sized> Walk<'_, '_, A> {
    /// 1行を見る。`members` はその行の残した変更（`kept` の番号）。
    fn line(&mut self, line: &Line, members: &[usize]) -> Result<LineResult, Stop> {
        let found = match detect::proposals(&mut self.tokens, &line.text) {
            Ok(found) => found,
            Err(DetectError::Analysis(_)) => return Ok(skip_line(Vec::new(), LineSkipReason::AnalysisError)),
            Err(other) => return Err(other.into()),
        };
        let mut open = Vec::new();
        let mut proposals = Vec::new();
        for proposal in found {
            let absolute = shifted(proposal.clone(), line.start);
            if touches(absolute.start, absolute.end, &self.protected) {
                proposals.push(unscored(absolute, Some(Blocked::Protected)));
            } else {
                open.push((proposals.len(), proposal));
                proposals.push(unscored(absolute, None));
            }
        }
        if open.len() > MAX_PROPOSALS {
            return Ok(skip_line(proposals, LineSkipReason::TooMany));
        }
        Ok(self.score(line, members, open, proposals)?)
    }

    /// 外していない直す所（`open`: 記録の番号と、行の上の直す所）を採点し、当てるものを選ぶ。
    fn score(
        &mut self,
        line: &Line,
        members: &[usize],
        open: Vec<(usize, Proposal)>,
        mut proposals: Vec<ScoredProposal>,
    ) -> Result<LineResult, ProofreadError> {
        let kept = local_kept(self.kept, members, line);
        let current = apply_edits(&line.text, &to_edits(&kept))?;
        let mut scored = Vec::with_capacity(open.len());
        for (index, proposal) in open {
            let local = self.scores.score_proposal(&line.text, &kept, &current, proposal)?;
            let record = &mut proposals[index];
            (record.lp_cand, record.lp_base, record.lp_cur) = (local.lp_cand, local.lp_base, local.lp_cur);
            scored.push((index, local));
        }
        let local: Vec<ScoredProposal> = scored.iter().map(|(_, local)| local.clone()).collect();
        let chosen = choose(&local).map(|position| scored[position].0);
        Ok(LineResult {
            proposals,
            chosen,
            skip: None,
        })
    }
}

fn skip_line(proposals: Vec<ScoredProposal>, reason: LineSkipReason) -> LineResult {
    LineResult {
        proposals,
        chosen: None,
        skip: Some(reason),
    }
}

/// 行ごとに見て、選んだ直しを当てる（`apply_intent_fix` の本体。状態と整合は確かめてある）。
pub(super) fn run<A: Analyzer + ?Sized>(
    base: &str,
    outcome: Stage2Outcome,
    romaji_protected: &[Span],
    analyzer: &A,
    scorer: &mut dyn LineScorer,
    cancel: &AtomicBool,
) -> Result<(Stage2Outcome, IntentFixOutput), ProofreadError> {
    let lines = sent_lines(base);
    let (by_line, unscorable) = group_by_line(&outcome.kept, &lines);
    let mut protected = protected_spans(base);
    protected.extend_from_slice(romaji_protected);
    let mut walk = Walk {
        kept: &outcome.kept,
        protected,
        tokens: Tokens::new(analyzer, cancel),
        scores: LineScores::new(scorer, cancel),
    };
    let output = match walk_lines(&mut walk, &lines, &by_line, &unscorable) {
        Ok(output) => output,
        Err(Stop::NotImplemented) => return Ok(skipped(outcome, IntentFixSkip::NotImplemented)),
        Err(Stop::Failed(error)) => return Err(error),
    };
    let mut outcome = outcome;
    for &index in &output.chosen {
        outcome = replace(base, outcome, &output.proposals[index].proposal)?;
    }
    Ok((outcome, output))
}

/// すべての行を見た記録（直しはまだ当てない）。
fn walk_lines<A: Analyzer + ?Sized>(
    walk: &mut Walk<'_, '_, A>,
    lines: &[Line],
    by_line: &[Vec<usize>],
    unscorable: &BTreeSet<usize>,
) -> Result<IntentFixOutput, Stop> {
    let mut output = IntentFixOutput::default();
    for (number, (line, members)) in lines.iter().zip(by_line).enumerate() {
        walk.tokens.check_cancel()?;
        let result = if unscorable.contains(&number) {
            skip_line(Vec::new(), LineSkipReason::UnscorableLine)
        } else {
            walk.line(line, members)?
        };
        let offset = output.proposals.len();
        output.chosen.extend(result.chosen.map(|index| offset + index));
        output.proposals.extend(result.proposals);
        if let Some(reason) = result.skip {
            output.line_skips.push(LineSkip { line: number, reason });
        }
    }
    output.failed_scores = walk.scores.failed;
    output.score_calls = walk.scores.calls;
    Ok(output)
}
