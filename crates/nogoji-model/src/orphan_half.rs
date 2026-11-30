//! 絞り込みの後: 段階2 の1つの書き換えのうち、片方の半分だけが戻って残った、もう片方の半分を戻す。
//! **Python に対応する処理はない（Rust だけ）**。
//!
//! 差分は、段階2 の1つの書き換えを、変わらない字をはさんだ2か所の変更に割ることがある。片方だけが戻ると、
//! 残った半分が行を壊す（例: 「会議はkういう流れ」→ 段階2「会議はこのような流れ」は、「k→このよ」が字数の上限で戻り、
//! 「いう→な」だけが残って「会議はkうな流れ」になっていた。「もうすこしかんがえ」→ 段階2「もう少ししかかんがえ」は、
//! 「すこ→少」が漢字を足すので戻り、挿入「しか」だけが残って「もうすこししかかんがえ」になっていた）。
//!
//! そこで、字数の上限（`RevertReason::TooLarge`）か漢字を足す変更（`RevertReason::KanjiAdded`）で戻った変更ごとに、
//! 次をすべて満たす残した変更も戻す（理由は `RevertReason::PartnerReverted`）。
//! - 同じ行にある（採点で戻す処理と同じ `score_gate::group_by_line` の分け方）。行にまたがる（改行を足すものを含む）きっかけは、
//!   触れる行のどれにもあるとみなす。残した変更は、送った行の1つに収まるものだけを見る（仮名だけの変更は改行を含まないので、
//!   差分から出る変更はいつも収まるか、どの行にも触れない。収まるかの判定は、念のための守り）
//! - `base` の位置で、戻った変更との間が1字以内（接する・重なるのは 0 字。挿入は start と end が同じ）
//! - 仮名だけの変更（元の表記と置き換えが、どちらも平仮名・片仮名・長音記号「ー」だけ。片方は空でよい（挿入・削除）が、
//!   両方が空ではない）。英字・数字・漢字・記号を含む変更は残す（例: 「mういちど」→ 段階2「もう一度」は、
//!   「いちど→一度」が上限で戻っても、「m→も」は正しい直しなので残し、「もういちど」になる）
//!
//! 「ー」を仮名に入れるのは、片仮名の語の一部で、語の書き換えの半分に入りうるから（`zenz_text::is_katakana` と同じ）。
//! かなの繰り返し記号（ゝゞヽヾ）は入れない（まれで、入れる例がまだない）。
//!
//! 直していない限界（あとで直す）:
//! - 1段だけ。この処理で戻した変更は、さらにその隣を戻すきっかけにならない（例: 「k→このよ」の隣の「いう→な」は戻すが、
//!   「いう→な」から1字だけ離れ、「k→このよ」から2字以上離れた仮名の直しは残る）。
//! - きっかけは字数の上限と漢字を足す変更だけ。ほかの理由（romaji の窓 `romaji_fixed`・採点 `low_score_gain` など）で戻った
//!   変更の隣は見ない。採点で戻す処理は、この処理の後に通る。
//! - 同じ行の中だけで見る。差分が書き換えを改行の両側に割ると（例: 「それわ\nえきに」→ 段階2「それは\n駅に」が
//!   「わ→は駅」と「えき→」に割れる）、行の違う半分が残る。
//! - 間が2字以上離れた半分は残す（書き換えが、変わらない字を2字以上はさんで割れたとき）。
//!
//! 漢字を足す変更を戻す処理（`kanji_addition`）の後に通す（その処理が戻した変更を、きっかけに使う）。

use std::collections::BTreeSet;

use nogoji_core::{apply_edits, Edit, KeptEdit, RevertReason, RevertedChange, Stage2Outcome, Stage2Status};

use crate::error::ProofreadError;
use crate::score_gate::{group_by_line, sent_lines, Line};
use crate::zenz_text::{is_hiragana, is_katakana};

/// 戻った変更と、もう片方の半分とみなす変更のあいだの字数の上限。
const MAX_GAP_CHARS: usize = 1;

/// この理由で戻った変更の隣を見る（字数の上限と、漢字を足す変更）。
fn is_trigger(reason: RevertReason) -> bool {
    matches!(reason, RevertReason::TooLarge | RevertReason::KanjiAdded)
}

/// 平仮名・片仮名・長音記号「ー」だけか（空も含む）。
fn is_kana_only(text: &str) -> bool {
    text.chars().all(|ch| is_hiragana(ch) || is_katakana(ch))
}

/// 仮名だけの変更か（元の表記と置き換えがどちらも仮名だけで、両方が空ではない）。
fn is_kana_edit(edit: &KeptEdit) -> bool {
    !(edit.before.is_empty() && edit.after.is_empty()) && is_kana_only(&edit.before) && is_kana_only(&edit.after)
}

/// 2つの変更 [start, end) のあいだの字数（接する・重なるときは 0）。
fn gap(a: &KeptEdit, b: &KeptEdit) -> usize {
    // 離れていれば片方だけが正、接する・重なるなら両方 0
    b.start.saturating_sub(a.end).max(a.start.saturating_sub(b.end))
}

/// 変更が、送った行の1つに収まるか（`group_by_line` が行に入れるときと同じ判定。改行を足す変更は収まらない）。
fn inside_one_line(edit: &KeptEdit, lines: &[Line]) -> bool {
    !edit.after.contains(['\n', '\r'])
        && lines
            .iter()
            .any(|line| line.start <= edit.start && edit.end <= line.end)
}

fn as_kept(change: &RevertedChange) -> KeptEdit {
    KeptEdit {
        start: change.start,
        end: change.end,
        before: change.before.clone(),
        after: change.after.clone(),
    }
}

/// 戻す変更（`kept` の番号）。きっかけは、受け取った時点で `reverted` にある変更だけ（この処理で戻すものは使わない。1段だけ）。
fn to_revert(base: &str, kept: &[KeptEdit], reverted: &[RevertedChange]) -> BTreeSet<usize> {
    let triggers: Vec<KeptEdit> = reverted
        .iter()
        .filter(|change| is_trigger(change.reason))
        .map(as_kept)
        .collect();
    if triggers.is_empty() {
        return BTreeSet::new();
    }
    // きっかけを前に、残した変更を後ろに並べて、同じ行の分け方で分ける（番号が `triggers.len()` 以上なら残した変更）。
    // 行にまたがるきっかけは、触れる行のどれにもある。残した変更は、1つの行に収まるものだけを候補にする
    let count = triggers.len();
    let all: Vec<KeptEdit> = triggers.into_iter().chain(kept.iter().cloned()).collect();
    let lines = sent_lines(base);
    let (by_line, _) = group_by_line(&all, &lines);
    by_line
        .iter()
        .flat_map(|members| {
            let (all, lines) = (&all, &lines);
            members
                .iter()
                .copied()
                .filter(move |&i| i >= count && is_kana_edit(&all[i]) && inside_one_line(&all[i], lines))
                .filter(move |&i| {
                    members
                        .iter()
                        .any(|&t| t < count && gap(&all[t], &all[i]) <= MAX_GAP_CHARS)
                })
                .map(move |i| i - count)
        })
        .collect()
}

/// 絞り込みの結果 `outcome`（`base` を段階2 に渡したもの）から、字数の上限か漢字を足す変更で戻った変更の、
/// 同じ行ですぐ隣（間が1字以内）に残った仮名だけの変更を戻した結果。
///
/// 戻した変更は `reverted` に `RevertReason::PartnerReverted` で足す。選り分けていない結果（空・付け足しあり）はそのまま。
pub(crate) fn revert_orphan_halves(base: &str, outcome: Stage2Outcome) -> Result<Stage2Outcome, ProofreadError> {
    if outcome.status != Stage2Status::Filtered {
        return Ok(outcome);
    }
    let chosen = to_revert(base, &outcome.kept, &outcome.reverted);
    if chosen.is_empty() {
        return Ok(outcome);
    }
    let (halves, kept): (Vec<_>, Vec<_>) = outcome
        .kept
        .into_iter()
        .enumerate()
        .partition(|(index, _)| chosen.contains(index));
    let kept: Vec<KeptEdit> = kept.into_iter().map(|(_, edit)| edit).collect();
    let edits: Vec<Edit> = kept
        .iter()
        .map(|e| Edit::new(e.start, e.end, e.after.clone()))
        .collect();
    let text = apply_edits(base, &edits)?;
    let mut reverted: Vec<RevertedChange> = outcome
        .reverted
        .into_iter()
        .chain(halves.into_iter().map(|(_, edit)| reverted_change(edit)))
        .collect();
    reverted.sort_by_key(|change| (change.start, change.end));
    Ok(Stage2Outcome {
        status: outcome.status,
        text,
        kept,
        reverted,
    })
}

fn reverted_change(edit: KeptEdit) -> RevertedChange {
    RevertedChange {
        start: edit.start,
        end: edit.end,
        before: edit.before,
        after: edit.after,
        reason: RevertReason::PartnerReverted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, end: usize, before: &str, after: &str) -> KeptEdit {
        KeptEdit {
            start,
            end,
            before: before.to_string(),
            after: after.to_string(),
        }
    }

    fn reverted(start: usize, end: usize, before: &str, after: &str, reason: RevertReason) -> RevertedChange {
        RevertedChange {
            start,
            end,
            before: before.to_string(),
            after: after.to_string(),
            reason,
        }
    }

    /// `base` に `kept` を当てた、選り分けた結果。
    fn filtered(base: &str, kept: Vec<KeptEdit>, reverted: Vec<RevertedChange>) -> Stage2Outcome {
        let edits: Vec<Edit> = kept
            .iter()
            .map(|e| Edit::new(e.start, e.end, e.after.clone()))
            .collect();
        Stage2Outcome {
            status: Stage2Status::Filtered,
            text: apply_edits(base, &edits).expect("当てる"),
            kept,
            reverted,
        }
    }

    #[test]
    fn kana_edits_are_kana_on_both_sides() {
        assert!(is_kana_edit(&edit(0, 2, "いう", "な")));
        assert!(is_kana_edit(&edit(3, 3, "", "しか")));
        assert!(is_kana_edit(&edit(3, 5, "えん", "")));
        assert!(is_kana_edit(&edit(0, 2, "コヒ", "コーヒ")));
        assert!(!is_kana_edit(&edit(3, 3, "", "")));
        assert!(!is_kana_edit(&edit(0, 1, "m", "も")));
        assert!(!is_kana_edit(&edit(0, 1, "1", "いち")));
        assert!(!is_kana_edit(&edit(0, 2, "すこ", "少")));
        assert!(!is_kana_edit(&edit(0, 1, "、", "")));
    }

    #[test]
    fn the_gap_counts_the_characters_between() {
        assert_eq!(gap(&edit(3, 4, "k", "このよ"), &edit(5, 7, "いう", "な")), 1);
        assert_eq!(gap(&edit(5, 7, "いう", "な"), &edit(3, 4, "k", "このよ")), 1);
        assert_eq!(gap(&edit(3, 4, "k", "このよ"), &edit(4, 4, "", "の")), 0);
        assert_eq!(gap(&edit(3, 5, "kう", "この"), &edit(4, 6, "うい", "")), 0);
        assert_eq!(gap(&edit(3, 4, "k", "このよ"), &edit(6, 7, "う", "")), 2);
    }

    #[test]
    fn an_outcome_that_was_not_filtered_is_left_alone() {
        for status in [Stage2Status::Empty, Stage2Status::Wrapped] {
            let outcome = Stage2Outcome {
                status,
                text: "前置き。はい".to_string(),
                kept: vec![edit(1, 2, "う", "な")],
                reverted: vec![reverted(0, 1, "k", "このよ", RevertReason::TooLarge)],
            };
            let same = revert_orphan_halves("kういう", outcome.clone()).expect("戻す");
            assert_eq!(same, outcome);
        }
    }

    #[test]
    fn only_too_large_and_kanji_added_reverts_look_at_their_neighbours() {
        let base = "会議はkういう流れ";
        for reason in [
            RevertReason::Protected,
            RevertReason::Kanji,
            RevertReason::RomajiFixed,
            RevertReason::KanjiDeleted,
            RevertReason::LowScoreGain,
            RevertReason::PartnerReverted,
        ] {
            let outcome = filtered(
                base,
                vec![edit(5, 7, "いう", "な")],
                vec![reverted(3, 4, "k", "このよ", reason)],
            );
            let same = revert_orphan_halves(base, outcome.clone()).expect("戻す");
            assert_eq!(same, outcome, "{reason:?}");
        }
        for reason in [RevertReason::TooLarge, RevertReason::KanjiAdded] {
            let outcome = filtered(
                base,
                vec![edit(5, 7, "いう", "な")],
                vec![reverted(3, 4, "k", "このよ", reason)],
            );
            let after = revert_orphan_halves(base, outcome).expect("戻す");
            assert_eq!(after.text, base, "{reason:?}");
        }
    }

    #[test]
    fn a_reverted_half_does_not_put_back_its_own_neighbour() {
        // 1段だけ（わかっていて残している限界）: 「いう→な」は「k→このよ」の隣なので戻す。「わ→は」は「いう→な」の隣
        // （間は「の」1字）だが、「k→このよ」からは4字離れているので残す
        let base = "会議はkういうのわ大事";
        let outcome = filtered(
            base,
            vec![edit(5, 7, "いう", "な"), edit(8, 9, "わ", "は")],
            vec![reverted(3, 4, "k", "このよ", RevertReason::TooLarge)],
        );
        let after = revert_orphan_halves(base, outcome).expect("戻す");
        assert_eq!(after.text, "会議はkういうのは大事");
        assert_eq!(after.kept, vec![edit(8, 9, "わ", "は")]);
        assert_eq!(
            after.reverted,
            vec![
                reverted(3, 4, "k", "このよ", RevertReason::TooLarge),
                reverted(5, 7, "いう", "な", RevertReason::PartnerReverted),
            ]
        );
    }

    #[test]
    fn a_kana_edit_on_another_line_is_kept() {
        // 「わ→は」は「xyz→やまだ」から改行の1字しか離れていないが、行が違うので残す
        let base = "それわ\nxyzが来た。";
        let outcome = filtered(
            base,
            vec![edit(2, 3, "わ", "は")],
            vec![reverted(4, 7, "xyz", "やまだ", RevertReason::TooLarge)],
        );
        let same = revert_orphan_halves(base, outcome.clone()).expect("戻す");
        assert_eq!(same, outcome);
        // 同じ行なら戻す
        let base = "それわxyzが来た。";
        let outcome = filtered(
            base,
            vec![edit(2, 3, "わ", "は")],
            vec![reverted(3, 6, "xyz", "やまだ", RevertReason::TooLarge)],
        );
        assert_eq!(revert_orphan_halves(base, outcome).expect("戻す").text, base);
    }

    #[test]
    fn a_kept_edit_that_is_not_inside_one_sent_line_is_kept() {
        // 残した変更は、1つの送った行の中に収まるときだけ候補にする（`group_by_line` の `inside` と同じ判定）。
        // 差分からは出ない形（仮名だけの変更は改行を含まないので、2行にまたがれない）を、位置だけで作って守りを確かめる:
        // [2, 4) は1行目の「わ」と改行にかかり、2行目の頭（4）に接する。2行目のきっかけ [4, 6) とは間が 0 字
        let base = "それわ\nえきに行く。";
        let outcome = filtered(
            base,
            vec![edit(2, 4, "わ", "")],
            vec![reverted(4, 6, "えき", "駅", RevertReason::KanjiAdded)],
        );
        let same = revert_orphan_halves(base, outcome.clone()).expect("戻す");
        assert_eq!(same, outcome);
    }

    /// 段階2 の出力を絞り込み、漢字を足す変更を戻したもの（この処理と漢字の削除を戻す処理の前）。
    fn after_kanji_additions(base: &str, stage2: &str) -> Stage2Outcome {
        let outcome =
            nogoji_core::final_output(base, stage2, &nogoji_core::FilterOptions::default()).expect("絞り込み");
        crate::kanji_addition::revert_kanji_additions(base, outcome).expect("漢字を足す変更を戻す")
    }

    #[test]
    fn the_order_with_kanji_deletion_does_not_change_these_results() {
        // 仮名の直しが漢字の削除の隣にある行。どちらの順に通しても同じ結果になる（この2つの文で確かめたもの）
        use crate::kanji_deletion::revert_kanji_deletions;
        for (base, stage2) in [
            ("会議室わkういう", "会室はこのような"),
            ("来週の会議室わabc", "来週の会室はやまだ"),
        ] {
            let outcome = after_kanji_additions(base, stage2);
            let this_first =
                revert_kanji_deletions(base, revert_orphan_halves(base, outcome.clone()).expect("戻す")).expect("戻す");
            let deletion_first =
                revert_orphan_halves(base, revert_kanji_deletions(base, outcome).expect("戻す")).expect("戻す");
            assert_eq!(this_first, deletion_first, "{base} → {stage2}");
            assert!(
                this_first
                    .reverted
                    .iter()
                    .any(|r| r.reason == RevertReason::KanjiDeleted),
                "{base} → {stage2}: {:?}",
                this_first.reverted
            );
        }
    }
}
