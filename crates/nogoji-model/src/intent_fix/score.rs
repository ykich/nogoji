//! 直す所の採点と、当てる直しの決め方（Python の試作 `collect.py` の採点と、`analyze2.py` の `ok()`）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{apply_edits, Edit, KeptEdit, RevertReason, RevertedChange, Stage2Outcome};

use super::detect::{Proposal, ProposalKind};
use super::{Cause, ScoredProposal, KATAKANA_MIN_GAIN, MIN_VS_CURRENT, PARTICLE_MIN_GAIN};
use crate::error::{ModelError, ProofreadError};
use crate::romaji_full::LineScorer;

/// 段階2 の変更 `edit` が、直す所 [start, end) に重なるか（Python の `overlaps`。挿入は両端も重なるとみなす）。
pub(super) fn overlaps(edit: &KeptEdit, start: usize, end: usize) -> bool {
    (edit.start < end && edit.end > start) || (edit.start == edit.end && start <= edit.start && edit.start <= end)
}

pub(super) fn to_edits<'a>(kept: impl IntoIterator<Item = &'a KeptEdit>) -> Vec<Edit> {
    kept.into_iter()
        .map(|edit| Edit::new(edit.start, edit.end, edit.after.clone()))
        .collect()
}

/// 直す所を、同じ位置の変更にしたもの。
pub(super) fn fix_edit(proposal: &Proposal) -> KeptEdit {
    KeptEdit {
        start: proposal.start,
        end: proposal.end,
        before: proposal.orig.clone(),
        after: proposal.cand.clone(),
    }
}

/// 直した文（`cand_full`）と、打ち間違いのままの文（`base_full`）。どちらも、直す所に重ならない段階2 の変更を当てる。
/// `text` と `kept` と `proposal` の位置は同じ文の上（行ごとに通すときは行の上）。
pub(super) fn full_texts(
    text: &str,
    kept: &[KeptEdit],
    proposal: &Proposal,
) -> Result<(String, String), ProofreadError> {
    let outside: Vec<&KeptEdit> = kept
        .iter()
        .filter(|edit| !overlaps(edit, proposal.start, proposal.end))
        .collect();
    let base_full = apply_edits(text, &to_edits(outside.iter().copied()))?;
    let fix = fix_edit(proposal);
    let cand_full = apply_edits(text, &to_edits(outside.into_iter().chain([&fix])))?;
    Ok((cand_full, base_full))
}

/// 行の点数を、同じ行は1回だけ求める。
pub(super) struct LineScores<'a> {
    scorer: &'a mut dyn LineScorer,
    cancel: &'a AtomicBool,
    cache: HashMap<String, Option<f64>>,
    pub(super) calls: usize,
    /// 想定外の失敗（`score_gate` と同じ数え方）
    pub(super) failed: usize,
}

impl<'a> LineScores<'a> {
    pub(super) fn new(scorer: &'a mut dyn LineScorer, cancel: &'a AtomicBool) -> Self {
        Self {
            scorer,
            cancel,
            cache: HashMap::new(),
            calls: 0,
            failed: 0,
        }
    }

    /// 行の点数（対数確率の合計）。空の行は 0（Python の試作の採点は、トークンがなければ 0 を返す）。
    /// 採点できない行は `None`（その直す所は当てない）。長すぎる・空の行は想定内、ほかの失敗と有限でない点数は
    /// `failed` に数える（`score_gate` と同じ）。
    fn score(&mut self, line: &str) -> Result<Option<f64>, ProofreadError> {
        if line.is_empty() {
            return Ok(Some(0.0));
        }
        if let Some(&score) = self.cache.get(line) {
            return Ok(score);
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ProofreadError::Cancelled);
        }
        self.calls += 1;
        let score = match self.scorer.score_line(line) {
            Ok(score) if score.log_prob.is_finite() => Some(score.log_prob),
            Err(ModelError::ContextOverflow { .. } | ModelError::EmptyPrompt) => None,
            Ok(_) | Err(_) => {
                self.failed += 1;
                None
            }
        };
        self.cache.insert(line.to_string(), score);
        Ok(score)
    }

    /// 直す所の3つの行を採点する。`line` は行の文、`kept` はその行の残した変更、`current` は今の出力の行
    /// （どれも位置は行の上）。
    pub(super) fn score_proposal(
        &mut self,
        line: &str,
        kept: &[KeptEdit],
        current: &str,
        proposal: Proposal,
    ) -> Result<ScoredProposal, ProofreadError> {
        let (cand_full, base_full) = full_texts(line, kept, &proposal)?;
        Ok(ScoredProposal {
            lp_cand: self.score(&cand_full)?,
            lp_base: self.score(&base_full)?,
            lp_cur: self.score(current)?,
            proposal,
            blocked: None,
        })
    }
}

/// `cand` が `orig` から1字消しただけか（Python の `pure_del`）。
fn is_pure_deletion(orig: &str, cand: &str) -> bool {
    let orig: Vec<char> = orig.chars().collect();
    let cand: Vec<char> = cand.chars().collect();
    cand.len() + 1 == orig.len()
        && (0..orig.len()).any(|index| orig[..index].iter().chain(&orig[index + 1..]).eq(cand.iter()))
}

/// 当ててよい直す所か（Python の試作の `ok()`。Tk=15・Tp=8・M=-3・nodel）。外した直す所と、点数がそろわないものは当てない。
pub(super) fn accepts(scored: &ScoredProposal) -> bool {
    let proposal = &scored.proposal;
    let (threshold, dropped) = match proposal.kind {
        ProposalKind::Particle => (PARTICLE_MIN_GAIN, proposal.cause == Cause::VoicingSmallKana),
        ProposalKind::KatakanaWord => (KATAKANA_MIN_GAIN, is_pure_deletion(&proposal.orig, &proposal.cand)),
    };
    let (Some(cand), Some(base), Some(current)) = (scored.lp_cand, scored.lp_base, scored.lp_cur) else {
        return false;
    };
    scored.blocked.is_none() && !dropped && cand - base >= threshold && cand - current >= MIN_VS_CURRENT
}

/// 当てる直す所の番号: 決まりを満たすうち `lp_cand` がいちばん大きいもの（同じなら先のもの。Python の `max`）。
pub(super) fn choose(scored: &[ScoredProposal]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (index, proposal) in scored.iter().enumerate() {
        let Some(score) = proposal.lp_cand.filter(|_| accepts(proposal)) else {
            continue;
        };
        if best.map_or(true, |(_, top)| score > top) {
            best = Some((index, score));
        }
    }
    best.map(|(index, _)| index)
}

/// 直しを当てる: 重なる段階2 の変更は `ReplacedByIntentFix` で戻し、直しを残した変更に足して、文を当て直す。
pub(super) fn replace(
    base: &str,
    outcome: Stage2Outcome,
    proposal: &Proposal,
) -> Result<Stage2Outcome, ProofreadError> {
    let (replaced, mut kept): (Vec<KeptEdit>, Vec<KeptEdit>) = outcome
        .kept
        .into_iter()
        .partition(|edit| overlaps(edit, proposal.start, proposal.end));
    kept.push(fix_edit(proposal));
    kept.sort_by_key(|edit| (edit.start, edit.end));
    let text = apply_edits(base, &to_edits(&kept))?;
    let mut reverted = outcome.reverted;
    reverted.extend(replaced.into_iter().map(|edit| RevertedChange {
        start: edit.start,
        end: edit.end,
        before: edit.before,
        after: edit.after,
        reason: RevertReason::ReplacedByIntentFix,
    }));
    reverted.sort_by_key(|change| (change.start, change.end));
    Ok(Stage2Outcome {
        status: outcome.status,
        text,
        kept,
        reverted,
    })
}
