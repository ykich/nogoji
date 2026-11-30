//! 絞り込みの後（romaji の窓・漢字を足す変更・半分だけ残った書き換え・漢字の削除を戻した後）: 段階2 が書き換えた行のうち、行の自然さをほとんど上げないものを
//! 元の行に戻す。**Python に対応する処理はない（Rust だけ）**。
//!
//! 段階2 は、正しい送り仮名などの仮名を別の仮名に書き換えることがある。絞り込みは仮名だけの変更を見ないので通ってしまう。
//! そこで段階2 のモデルの採点（判定役と同じ `LineScorer`。行の対数確率の合計）で、行ごとに「上げ幅」を測る:
//!
//! - 行 = 段階2 が1回で生成する単位（`split_pieces(base, STAGE2_SPLIT)` の送る断片。行頭・行末の空白と改行は含まない）
//! - 上げ幅 = 点数（その行に残した変更をすべて当てた行）− 点数（元の行）
//! - 上げ幅が [`MIN_SCORE_GAIN`] 未満の行は、その行の残した変更を**すべて**戻す。以上なら、すべて残す
//!
//! 変更ごとではなく行ごとに決める理由: 差分は語の移動を、合わない2つの半分（例: 「海と山」→「山と海」は挿入「山と」と
//! 削除「と山」）に割る。
//! 変更ごとに戻すと半分だけが戻り、語が消えたり2回になったりする。行ごとなら、行は必ず元の行か段階2 の（残した変更を
//! 当てた）行のどちらかになり、混ざらない。
//! ただしパイプラインでは、漢字を含む移動（この例）は、採点の前に `kanji_addition` が2つの半分を組で戻す。
//! ここで行ごとに決めることが効くのは、仮名だけの移動のとき。
//!
//! 採点しない（その行の変更を残す）もの: 1つの行に収まらない変更（改行や行頭・行末の空白にかかる・改行を足す）が触れる行と、
//! 採点できない行（採点のコンテキスト 512 トークンに入らない長い行・空の行・採点の失敗・点数が有限でない）。
//! 数は [`ScoreGateStats`] に残す（想定外の失敗と有限でない点数は `failed_scores` に分ける）。
//! どの送る行にも触れない変更（行頭・行末の空白や改行の中だけの変更）は、採点せずに残し、数にも入れない。
//! 取り消しは、採点を呼ぶ前ごとに確かめる。
//!
//! 限界: 点数は合計の対数確率なので、長くなる行（例: 正しい助詞の挿入）は上げ幅が小さく出て、短くなる行（誤った削除）は
//! 大きく出る。誤った削除は止められない。

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{
    apply_edits, split_pieces, Edit, KeptEdit, RevertReason, RevertedChange, Stage2Outcome, Stage2Status,
};
use serde::Serialize;

use crate::error::{ModelError, ProofreadError};
use crate::pipeline::STAGE2_SPLIT;
use crate::romaji_full::LineScorer;

/// 段階2 が書き換えた行を残す、上げ幅（行の対数確率の合計の差）の下限。これより小さい行は元に戻す（ちょうど 2.0 は残す）。
///
/// dev の4つの組で、段階2 が残した変更 77 個（正しい直し 64、正しい文での誤った変更 6、誤りのある文での誤った変更 7）を、
/// 段階2 に渡した行にその変更だけを当てて測った（2026-11-28）。+2 未満を戻すと、正しい文での誤った変更 6 個のうち
/// 3 個を戻し、正しい直しは 64 個のうち 1 個も戻さなかった（正しい直しの上げ幅の最小は +3.22）。
/// この測り方が行ごとの上げ幅と同じになるのは、変更が1か所の行だけ。変更が2か所以上の行での閾値は確かめていない。
pub const MIN_SCORE_GAIN: f64 = 2.0;

/// 採点で決めた行の数と、採点を呼んだ回数（記録用。文は含まない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct ScoreGateStats {
    /// 上げ幅を測れた行（段階2 の変更が残っていた行のうち）
    pub scored_lines: usize,
    /// 上げ幅が小さく、元に戻した行（`scored_lines` のうち）
    pub reverted_lines: usize,
    /// 測れずに変更を残した行（行に収まらない変更が触れる・採点できない）
    pub unscored_lines: usize,
    /// 採点の想定外の失敗（長すぎる・空の行のほか。llama.cpp の評価の失敗、有限でない点数など）。その行の変更は残す
    pub failed_scores: usize,
    /// 採点を呼んだ回数（同じ行は1回だけ採点する）
    pub score_calls: usize,
}

/// 絞り込みの結果 `outcome`（`base` を段階2 に渡したもの）から、上げ幅が [`MIN_SCORE_GAIN`] 未満の行の変更をすべて戻した結果。
/// 戻した変更は `reverted` に `RevertReason::LowScoreGain` で足す。選り分けていない結果（空・付け足しあり）はそのまま。
pub fn revert_low_score_gains(
    base: &str,
    outcome: Stage2Outcome,
    scorer: &mut dyn LineScorer,
    cancel: &AtomicBool,
) -> Result<(Stage2Outcome, ScoreGateStats), ProofreadError> {
    if outcome.status != Stage2Status::Filtered || outcome.kept.is_empty() {
        return Ok((outcome, ScoreGateStats::default()));
    }
    let mut gate = Gate {
        scorer,
        cancel,
        cache: HashMap::new(),
        stats: ScoreGateStats::default(),
    };
    let lines = sent_lines(base);
    let (by_line, unscorable) = group_by_line(&outcome.kept, &lines);
    let mut low = BTreeSet::new();
    for (index, (line, members)) in lines.iter().zip(&by_line).enumerate() {
        if members.is_empty() {
            continue;
        }
        if unscorable.contains(&index) {
            gate.stats.unscored_lines += 1;
            continue;
        }
        if gate.is_low_gain(line, &outcome.kept, members)? {
            low.extend(members.iter().copied());
        }
    }
    let stats = gate.stats;
    if low.is_empty() {
        return Ok((outcome, stats));
    }
    Ok((revert(base, outcome, &low)?, stats))
}

/// 段階2 に送る行（`split_pieces` の送る断片）。位置は `base` の文字の番号。
/// 1字ずつに割れた漢字を直す処理（`split_kanji`）も、同じ行で採点する。
pub(crate) struct Line {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) text: String,
}

pub(crate) fn sent_lines(base: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut position = 0;
    for piece in split_pieces(base, STAGE2_SPLIT) {
        let length = piece.text.chars().count();
        if piece.send {
            lines.push(Line {
                start: position,
                end: position + length,
                text: piece.text,
            });
        }
        position += length;
    }
    lines
}

/// 変更（`kept` の番号）を、収まる行ごとに分ける。1つの行に収まらない変更（改行を足す変更も、当てると行が割れるので
/// 収まらないとみなす）が触れる行の番号も返す（その行は採点せず、変更をすべて残す）。
/// 漢字を足す変更を戻す処理（`kanji_addition`）も、移動の組を探すのに同じ分け方を使う。
pub(crate) fn group_by_line(kept: &[KeptEdit], lines: &[Line]) -> (Vec<Vec<usize>>, BTreeSet<usize>) {
    let mut by_line = vec![Vec::new(); lines.len()];
    let mut unscorable = BTreeSet::new();
    for (index, edit) in kept.iter().enumerate() {
        let adds_line_break = edit.after.contains(['\n', '\r']);
        let inside = lines
            .iter()
            .position(|line| line.start <= edit.start && edit.end <= line.end);
        match inside {
            Some(line) if !adds_line_break => by_line[line].push(index),
            _ => {
                for (number, line) in lines.iter().enumerate() {
                    if line.start <= edit.end && edit.start <= line.end {
                        by_line[number].push(index);
                        unscorable.insert(number);
                    }
                }
            }
        }
    }
    (by_line, unscorable)
}

struct Gate<'a> {
    scorer: &'a mut dyn LineScorer,
    cancel: &'a AtomicBool,
    /// 行 → 点数（採点できなかった行は `None`）。同じ行は1回だけ採点する
    cache: HashMap<String, Option<f64>>,
    stats: ScoreGateStats,
}

impl Gate<'_> {
    /// 行の点数（対数確率の合計）。採点の前に取り消しを確かめる。採点できない行は `None`（その行の変更は残す）。
    fn score(&mut self, line: &str) -> Result<Option<f64>, ProofreadError> {
        if let Some(&score) = self.cache.get(line) {
            return Ok(score);
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ProofreadError::Cancelled);
        }
        self.stats.score_calls += 1;
        let score = match self.scorer.score_line(line) {
            Ok(score) if score.log_prob.is_finite() => Some(score.log_prob),
            // 長すぎる・空の行は、採点できない行として扱う（判定役の「点数なし」と同じ）
            Err(ModelError::ContextOverflow { .. } | ModelError::EmptyPrompt) => None,
            // それ以外（llama.cpp の評価の失敗・有限でない点数）も変更は残すが、数を分けて残す
            Ok(_) | Err(_) => {
                self.stats.failed_scores += 1;
                None
            }
        };
        self.cache.insert(line.to_string(), score);
        Ok(score)
    }

    /// 行 `line` の変更 `members`（`kept` の番号）をすべて当てた行の上げ幅が、`MIN_SCORE_GAIN` 未満か。
    /// 採点できなければ `false`（残す）。
    fn is_low_gain(&mut self, line: &Line, kept: &[KeptEdit], members: &[usize]) -> Result<bool, ProofreadError> {
        let edits: Vec<Edit> = members
            .iter()
            .map(|&index| {
                let edit = &kept[index];
                Edit::new(edit.start - line.start, edit.end - line.start, edit.after.clone())
            })
            .collect();
        let full = self.score(&apply_edits(&line.text, &edits)?)?;
        let original = match full {
            Some(_) => self.score(&line.text)?,
            None => None,
        };
        let (Some(full), Some(original)) = (full, original) else {
            self.stats.unscored_lines += 1;
            return Ok(false);
        };
        self.stats.scored_lines += 1;
        let low = full - original < MIN_SCORE_GAIN;
        self.stats.reverted_lines += usize::from(low);
        Ok(low)
    }
}

/// `low`（`kept` の番号）を戻し、残りの変更だけを `base` に当て直す。
fn revert(base: &str, outcome: Stage2Outcome, low: &BTreeSet<usize>) -> Result<Stage2Outcome, ProofreadError> {
    let mut reverted = Vec::new();
    let mut kept = Vec::new();
    for (index, edit) in outcome.kept.into_iter().enumerate() {
        if low.contains(&index) {
            reverted.push(edit);
        } else {
            kept.push(edit);
        }
    }
    let edits: Vec<Edit> = kept
        .iter()
        .map(|e| Edit::new(e.start, e.end, e.after.clone()))
        .collect();
    let text = apply_edits(base, &edits)?;
    let mut all_reverted = outcome.reverted;
    all_reverted.extend(reverted.into_iter().map(|e| RevertedChange {
        start: e.start,
        end: e.end,
        before: e.before,
        after: e.after,
        reason: RevertReason::LowScoreGain,
    }));
    all_reverted.sort_by_key(|change| (change.start, change.end));
    Ok(Stage2Outcome {
        status: outcome.status,
        text,
        kept,
        reverted: all_reverted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::LineScore;
    use nogoji_core::{final_output, FilterOptions};

    /// 決めた行だけに点数を返す採点。`None` の行は採点できない行（空の行と同じ）。知らない行（改行を含む行も）は試験の失敗にする。
    struct FakeScorer<'a> {
        scores: HashMap<String, Option<f64>>,
        calls: Vec<String>,
        /// 1回目の採点の後に立てる取り消し
        cancel_after_first: Option<&'a AtomicBool>,
        /// この行の採点は、llama.cpp の失敗（想定外の失敗）にする
        failing: Vec<String>,
    }

    impl FakeScorer<'_> {
        fn new(scores: &[(&str, Option<f64>)]) -> Self {
            Self {
                scores: scores.iter().map(|(line, score)| (line.to_string(), *score)).collect(),
                calls: Vec::new(),
                cancel_after_first: None,
                failing: Vec::new(),
            }
        }
    }

    impl LineScorer for FakeScorer<'_> {
        fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
            assert!(!line.contains(['\n', '\r']), "改行を含む行を採点した: {line:?}");
            self.calls.push(line.to_string());
            if let Some(flag) = self.cancel_after_first {
                flag.store(true, Ordering::Relaxed);
            }
            if self.failing.iter().any(|failing| failing == line) {
                return Err(ModelError::Llama {
                    operation: "採点",
                    message: "偽の失敗".to_string(),
                });
            }
            let score = *self
                .scores
                .get(line)
                .unwrap_or_else(|| panic!("決めていない行を採点した: {line:?}"));
            let log_prob = score.ok_or(ModelError::EmptyPrompt)?;
            Ok(LineScore {
                log_prob,
                tokens: 1,
                chars: line.chars().count(),
                end_log_prob: 0.0,
            })
        }
    }

    fn filtered(base: &str, stage2: &str) -> Stage2Outcome {
        let outcome = final_output(base, stage2, &FilterOptions::default()).expect("絞り込み");
        assert_eq!(outcome.status, Stage2Status::Filtered);
        outcome
    }

    fn gate(base: &str, stage2: &str, scorer: &mut FakeScorer) -> (Stage2Outcome, ScoreGateStats) {
        let never = AtomicBool::new(false);
        revert_low_score_gains(base, filtered(base, stage2), scorer, &never).expect("採点で戻す")
    }

    fn pairs(edits: &[KeptEdit]) -> Vec<(&str, &str)> {
        edits.iter().map(|e| (e.before.as_str(), e.after.as_str())).collect()
    }

    fn stats(scored: usize, reverted: usize, unscored: usize, failed: usize, calls: usize) -> ScoreGateStats {
        ScoreGateStats {
            scored_lines: scored,
            reverted_lines: reverted,
            unscored_lines: unscored,
            failed_scores: failed,
            score_calls: calls,
        }
    }

    #[test]
    fn a_line_whose_kana_edit_barely_changes_the_score_is_put_back() {
        let base = "駅まで歩いて行く。";
        let mut scorer = FakeScorer::new(&[("駅まで歩きて行く。", Some(-30.0)), (base, Some(-29.5))]);
        let (outcome, stats_) = gate(base, "駅まで歩きて行く。", &mut scorer);
        assert_eq!(outcome.text, base);
        assert!(outcome.kept.is_empty());
        assert_eq!(
            outcome.reverted,
            vec![RevertedChange {
                start: 4,
                end: 5,
                before: "い".to_string(),
                after: "き".to_string(),
                reason: RevertReason::LowScoreGain,
            }]
        );
        assert_eq!(RevertReason::LowScoreGain.as_str(), "low_score_gain");
        assert_eq!(stats_, stats(1, 1, 0, 0, 2));
    }

    #[test]
    fn a_line_whose_edit_raises_the_score_a_lot_is_kept() {
        let base = "今日わ晴れです。";
        let mut scorer = FakeScorer::new(&[("今日は晴れです。", Some(-20.0)), (base, Some(-30.0))]);
        let (outcome, stats_) = gate(base, "今日は晴れです。", &mut scorer);
        assert_eq!(outcome.text, "今日は晴れです。");
        assert_eq!(pairs(&outcome.kept), vec![("わ", "は")]);
        assert!(outcome.reverted.is_empty());
        assert_eq!(stats_, stats(1, 0, 0, 0, 2));
    }

    /// 語の移動を、差分が合わない2つの半分に割る文（挿入「山と」と削除「と山」。どちらも 2 字なので絞り込みを通る）。
    const MOVE_BASE: &str = "海と山へ行く。";
    const MOVED: &str = "山と海へ行く。";

    #[test]
    fn a_move_split_into_non_matching_halves_is_never_half_reverted() {
        let precondition = filtered(MOVE_BASE, MOVED);
        assert_eq!(precondition.kept.len(), 2, "移動が2か所に割れる");
        assert_eq!(
            pairs(&precondition.kept),
            vec![("", "山と"), ("と山", "")],
            "半分どうしが合わない"
        );
        // 採点するのは元の行と全部当てた行だけ（半分だけを当てた行は決めていないので、採点したら失敗する）
        let mut low = FakeScorer::new(&[(MOVED, Some(-20.0)), (MOVE_BASE, Some(-21.0))]);
        let (reverted, _) = gate(MOVE_BASE, MOVED, &mut low);
        assert_eq!(reverted.text, MOVE_BASE);
        assert_eq!(reverted.reverted.len(), 2);
        let mut high = FakeScorer::new(&[(MOVED, Some(-20.0)), (MOVE_BASE, Some(-30.0))]);
        let (kept, _) = gate(MOVE_BASE, MOVED, &mut high);
        assert_eq!(kept.text, MOVED);
        assert!(kept.reverted.is_empty());
    }

    #[test]
    fn a_line_with_a_good_and_a_bad_edit_is_decided_as_a_whole() {
        let base = "今日わ駅まで歩いて行く。";
        let stage2 = "今日は駅まで歩きて行く。";
        // 行の上げ幅が +8 なら、誤った「い→き」も含めて全部残す
        let mut high = FakeScorer::new(&[(stage2, Some(-30.0)), (base, Some(-38.0))]);
        let (kept, _) = gate(base, stage2, &mut high);
        assert_eq!(kept.text, stage2);
        assert_eq!(pairs(&kept.kept), vec![("わ", "は"), ("い", "き")]);
        // 行の上げ幅が −1 なら、正しい「わ→は」も含めて全部戻す
        let mut low = FakeScorer::new(&[(stage2, Some(-30.0)), (base, Some(-29.0))]);
        let (reverted, _) = gate(base, stage2, &mut low);
        assert_eq!(reverted.text, base);
        assert!(reverted.kept.is_empty());
        assert!(reverted.reverted.iter().all(|r| r.reason == RevertReason::LowScoreGain));
    }

    #[test]
    fn each_line_of_a_multi_line_text_is_decided_on_its_own() {
        // 2行目は行頭に空白がある（空白は段階2 に送らないので、採点する行にも含めない）
        let base = "今日わ晴れ。\n  駅まで歩いて行く。";
        let stage2 = "今日は晴れ。\n  駅まで歩きて行く。";
        let mut scorer = FakeScorer::new(&[
            ("今日は晴れ。", Some(-10.0)),
            ("今日わ晴れ。", Some(-20.0)),
            ("駅まで歩きて行く。", Some(-30.0)),
            ("駅まで歩いて行く。", Some(-29.0)),
        ]);
        let (outcome, stats_) = gate(base, stage2, &mut scorer);
        assert_eq!(outcome.text, "今日は晴れ。\n  駅まで歩いて行く。");
        assert_eq!(pairs(&outcome.kept), vec![("わ", "は")]);
        assert_eq!(outcome.reverted.len(), 1);
        assert_eq!(outcome.reverted[0].start, 13);
        assert_eq!(stats_, stats(2, 1, 0, 0, 4));
    }

    #[test]
    fn line_positions_count_both_characters_of_a_crlf() {
        let base = "今日わ晴れ。\r\n駅まで歩いて行く。";
        let stage2 = "今日は晴れ。\r\n駅まで歩きて行く。";
        let mut scorer = FakeScorer::new(&[
            ("今日は晴れ。", Some(-10.0)),
            ("今日わ晴れ。", Some(-20.0)),
            ("駅まで歩きて行く。", Some(-30.0)),
            ("駅まで歩いて行く。", Some(-29.0)),
        ]);
        let (outcome, _) = gate(base, stage2, &mut scorer);
        assert_eq!(outcome.text, "今日は晴れ。\r\n駅まで歩いて行く。");
        assert_eq!(outcome.reverted.len(), 1);
        assert_eq!(outcome.reverted[0].start, 12);
    }

    #[test]
    fn a_gain_of_exactly_the_threshold_is_kept() {
        let base = "駅まで歩いて行く。";
        let stage2 = "駅まで歩きて行く。";
        let mut exactly = FakeScorer::new(&[(stage2, Some(-10.0)), (base, Some(-12.0))]);
        let (kept, _) = gate(base, stage2, &mut exactly);
        assert_eq!(kept.text, stage2);
        let mut just_below = FakeScorer::new(&[(stage2, Some(-10.0)), (base, Some(-11.5))]);
        let (reverted, _) = gate(base, stage2, &mut just_below);
        assert_eq!(reverted.text, base);
    }

    #[test]
    fn a_score_that_is_not_finite_is_a_failure_and_the_line_is_kept() {
        let base = "駅まで歩いて行く。";
        let stage2 = "駅まで歩きて行く。";
        for bad in [f64::NEG_INFINITY, f64::NAN, f64::INFINITY] {
            let mut scorer = FakeScorer::new(&[(stage2, Some(-30.0)), (base, Some(bad))]);
            let (outcome, stats_) = gate(base, stage2, &mut scorer);
            assert_eq!(outcome.text, stage2, "点数 {bad}");
            assert_eq!(stats_, stats(0, 0, 1, 1, 2), "点数 {bad}");
        }
    }

    #[test]
    fn lines_that_cannot_be_scored_keep_their_edits() {
        let base = "今日わ晴れ。\n駅まで歩いて行く。";
        let stage2 = "今日は晴れ。\n駅まで歩きて行く。";
        // 1行目は全部当てた行が採点できない（長すぎる・空と同じ扱い）、2行目は元の行の採点が想定外の失敗
        let mut scorer = FakeScorer::new(&[("今日は晴れ。", None), ("今日わ晴れ。", Some(-20.0))]);
        scorer.scores.insert("駅まで歩きて行く。".to_string(), Some(-30.0));
        scorer.failing.push("駅まで歩いて行く。".to_string());
        let (outcome, stats_) = gate(base, stage2, &mut scorer);
        assert_eq!(outcome.text, stage2);
        assert!(outcome.reverted.is_empty());
        assert_eq!(
            (stats_.scored_lines, stats_.unscored_lines, stats_.failed_scores),
            (0, 2, 1)
        );
    }

    #[test]
    fn the_same_line_is_scored_only_once() {
        let base = "今日わ晴れ。\n今日わ晴れ。";
        let stage2 = "今日は晴れ。\n今日は晴れ。";
        let mut scorer = FakeScorer::new(&[("今日は晴れ。", Some(-10.0)), ("今日わ晴れ。", Some(-20.0))]);
        let (outcome, stats_) = gate(base, stage2, &mut scorer);
        assert_eq!(outcome.text, stage2);
        assert_eq!(stats_, stats(2, 0, 0, 0, 2));
    }

    #[test]
    fn cancelling_between_scoring_calls_stops_the_gate() {
        let base = "駅まで歩いて行く。";
        let stage2 = "駅まで歩きて行く。";
        let cancel = AtomicBool::new(false);
        let mut scorer = FakeScorer::new(&[(stage2, Some(-30.0)), (base, Some(-29.5))]);
        scorer.cancel_after_first = Some(&cancel);
        let result = revert_low_score_gains(base, filtered(base, stage2), &mut scorer, &cancel);
        assert!(matches!(result, Err(ProofreadError::Cancelled)));
        assert_eq!(scorer.calls.len(), 1);
    }

    #[test]
    fn a_cancel_set_before_the_gate_stops_it_before_any_scoring() {
        let base = "駅まで歩いて行く。";
        let cancel = AtomicBool::new(true);
        let mut scorer = FakeScorer::new(&[]);
        let result = revert_low_score_gains(base, filtered(base, "駅まで歩きて行く。"), &mut scorer, &cancel);
        assert!(matches!(result, Err(ProofreadError::Cancelled)));
        assert!(scorer.calls.is_empty());
    }

    #[test]
    fn an_unfiltered_outcome_or_one_without_edits_is_not_scored() {
        let mut scorer = FakeScorer::new(&[]);
        let never = AtomicBool::new(false);
        let wrapped = Stage2Outcome {
            status: Stage2Status::Wrapped,
            text: "はい、直しました。".to_string(),
            kept: Vec::new(),
            reverted: Vec::new(),
        };
        let (same, stats_) = revert_low_score_gains("今日", wrapped.clone(), &mut scorer, &never).expect("採点");
        assert_eq!((same, stats_), (wrapped, ScoreGateStats::default()));
        let unchanged = filtered("今日は晴れ。", "今日は晴れ。");
        let (same, _) = revert_low_score_gains("今日は晴れ。", unchanged.clone(), &mut scorer, &never).expect("採点");
        assert_eq!(same, unchanged);
        assert!(scorer.calls.is_empty());
    }

    fn kept_edit(start: usize, end: usize, before: &str, after: &str) -> KeptEdit {
        KeptEdit {
            start,
            end,
            before: before.to_string(),
            after: after.to_string(),
        }
    }

    /// 選り分けた結果を、変更から直接作る（差分がまず作らない形を試すため）。
    fn outcome_with(base: &str, kept: Vec<KeptEdit>) -> Stage2Outcome {
        let edits: Vec<Edit> = kept
            .iter()
            .map(|e| Edit::new(e.start, e.end, e.after.clone()))
            .collect();
        Stage2Outcome {
            status: Stage2Status::Filtered,
            text: apply_edits(base, &edits).expect("当てはめ"),
            kept,
            reverted: Vec::new(),
        }
    }

    #[test]
    fn lines_touched_by_an_edit_across_a_line_break_keep_all_their_edits_unscored() {
        let never = AtomicBool::new(false);
        // 改行を消す変更は2つの行に触れる。1行目の「わ→は」も採点せずに残す（行を混ぜない）
        let base = "今日わ\n晴れ。";
        let mut scorer = FakeScorer::new(&[]);
        let across = outcome_with(base, vec![kept_edit(2, 3, "わ", "は"), kept_edit(3, 4, "\n", "")]);
        let (same, stats_) = revert_low_score_gains(base, across.clone(), &mut scorer, &never).expect("採点");
        assert_eq!(same, across);
        assert_eq!(stats_, stats(0, 0, 2, 0, 0));
        // 行の中に改行を足す変更（採点する行が2行になる）
        let base = "今日は晴れ。";
        let split = outcome_with(base, vec![kept_edit(3, 3, "", "\n")]);
        let (same, stats_) = revert_low_score_gains(base, split.clone(), &mut scorer, &never).expect("採点");
        assert_eq!(same, split);
        assert_eq!(stats_, stats(0, 0, 1, 0, 0));
    }

    #[test]
    fn an_insert_at_the_start_of_an_indented_line_is_scored_on_that_line() {
        let base = "一行目。\n  駅まで行く。";
        let mut scorer = FakeScorer::new(&[("では駅まで行く。", Some(-30.0)), ("駅まで行く。", Some(-29.0))]);
        let never = AtomicBool::new(false);
        let inserted = outcome_with(base, vec![kept_edit(7, 7, "", "では")]);
        let (outcome, stats_) = revert_low_score_gains(base, inserted, &mut scorer, &never).expect("採点");
        assert_eq!(outcome.text, base);
        assert_eq!(stats_, stats(1, 1, 0, 0, 2));
    }
}
