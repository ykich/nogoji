//! 絞り込みの後: 段階2 が、漢字のない所に漢字を足した変更を戻す。**Python に対応する処理はない（Rust だけ）**。
//!
//! 戻すのは、元の表記に漢字がなく、置き換えに漢字がある変更。仮名を漢字にする置き換え（例: 「あっている」→「合っている」
//! 「えき」→「駅」）と、漢字を含む挿入（例: 「本です」→「本当です」）。両側に漢字がある変更は、絞り込み
//! （`RevertReason::Kanji`）がもう戻している。なので、この処理の後は、段階2 が漢字を足すことはない。
//!
//! 段階2 は、正しい仮名を漢字にすることがある。また、書き換えの半分だけが残って、行が壊れることがある
//! （例: 「すこしかんがえさせて」→「いくつか考えさせて」は、「すこし→いくつ」が字数の上限で戻り、「すこしか考えさせて」になっていた）。
//! 仮名を漢字にして打ち間違いを直すことも、抜けた漢字を足すこともできなくなる。
//!
//! 漢字の移動の組: 差分は語の移動を、漢字を足す変更と、同じ漢字を消す変更の2つに割る（例: 「海と山」→「山と海」は
//! 挿入「山と」と削除「と山」、「議会室」→「会議室」は挿入「会」と削除「会」）。漢字を足す半分だけを戻すと、行から語が消える。
//! そこで、漢字を足す変更を戻すときは、同じ行（採点で戻す処理と同じ `score_gate::group_by_line` の分け方）の残した変更のうち、
//! 元の表記に、その変更が足した漢字のどれかがあるものも戻す。理由はどちらも `RevertReason::KanjiAdded`
//! （漢字を足す変更と、その組の半分）。同じ行の関係のない仮名の直し（例: 「わ→は」）は残す。
//!
//! 直していない限界（あとで直す）:
//! - 組を探すのは、この処理が戻す漢字を足す変更だけ。漢字を足す半分を、前の段がもう戻していたときは（理由は問わない。
//!   絞り込みの字数の上限 `too_large` や、romaji の窓 `romaji_fixed`）、組を探さず、削除の半分だけが残る
//!   （例: 「今日わ海と山へ行く。」→「今日は山と海へ行く。」は「わ→は山と」が上限で戻り、「今日わ海へ行く。」になる。
//!   「海と山へ」→「山と海へ」で窓が文頭に接すると、「山と」が窓で戻り、「海へ」になる）。
//!   残った半分が仮名だけで、戻った半分のすぐ隣にあれば、次の処理（`orphan_half`）が戻す。漢字を含む半分（この例の「と山」）は戻らない。
//! - 組かどうかは、消した字に足した漢字があるかだけで決める。同じ行で、足した漢字と同じ字を続けて打った跡を消す直しは、
//!   移動の半分と見分けられないので、組として一緒に戻る（例: 「やまへ行く。山山が見える。」→「山へ行く。山が見える。」は、
//!   「山山→山」も戻り、元の行のまま）。跡を組から外すと、同じ字の隣の漢字を動かす移動（例: 「議会会館」→「会議会館」）が半分だけになる。
//! - 組は同じ行の中だけで探す。2行にまたがる移動（例: 「海と\n山へ」→「山と\n海へ」）は「海と\nへ」になる
//!   （1行目の挿入「山と」はここで戻り、そのすぐ隣の「と」の削除は次の処理 `orphan_half` が戻す。2行目の「山」の削除は残る）。
//!   1行に収まらない漢字を足す変更（改行と漢字を一緒に足す変更など）は戻すが、組は探さない。
//!
//! 半分だけ残った書き換えのもう半分を戻す処理（`orphan_half`）と、漢字の削除を戻す処理（`kanji_deletion`）の前に通す。

use std::collections::BTreeSet;

use nogoji_core::{
    apply_edits, has_kanji, is_kanji, Edit, KeptEdit, RevertReason, RevertedChange, Stage2Outcome, Stage2Status,
};

use crate::error::ProofreadError;
use crate::score_gate::{group_by_line, sent_lines};

/// 変更が漢字を足すか（元の表記に漢字がなく、置き換えに漢字がある。挿入も含む）。
fn adds_kanji(edit: &KeptEdit) -> bool {
    !has_kanji(&edit.before) && has_kanji(&edit.after)
}

/// `other` の元の表記に、`addition` が足した漢字のどれかがあるか（漢字の移動のもう半分）。
fn removes_added_kanji(addition: &KeptEdit, other: &KeptEdit) -> bool {
    other
        .before
        .chars()
        .any(|ch| is_kanji(ch) && addition.after.contains(ch))
}

/// 戻す変更（`kept` の番号）: 漢字を足す変更と、同じ行でその組になる変更。
fn to_revert(base: &str, kept: &[KeptEdit]) -> BTreeSet<usize> {
    let mut chosen: BTreeSet<usize> = (0..kept.len()).filter(|&i| adds_kanji(&kept[i])).collect();
    if chosen.is_empty() {
        return chosen;
    }
    let (by_line, _) = group_by_line(kept, &sent_lines(base));
    let partners: Vec<usize> = by_line
        .iter()
        .flat_map(|members| {
            members.iter().copied().filter(move |&other| {
                members
                    .iter()
                    .any(|&added| adds_kanji(&kept[added]) && removes_added_kanji(&kept[added], &kept[other]))
            })
        })
        .collect();
    chosen.extend(partners);
    chosen
}

/// 絞り込みの結果 `outcome`（`base` を段階2 に渡したもの）から、漢字を足す変更（`adds_kanji`）と、
/// 同じ行でその組になる変更（`removes_added_kanji`）を戻した結果。
///
/// 戻した変更は `reverted` に `RevertReason::KanjiAdded` で足す。選り分けていない結果（空・付け足しあり）はそのまま。
pub(crate) fn revert_kanji_additions(base: &str, outcome: Stage2Outcome) -> Result<Stage2Outcome, ProofreadError> {
    if outcome.status != Stage2Status::Filtered {
        return Ok(outcome);
    }
    let chosen = to_revert(base, &outcome.kept);
    if chosen.is_empty() {
        return Ok(outcome);
    }
    let mut additions = Vec::new();
    let mut kept = Vec::new();
    for (index, edit) in outcome.kept.into_iter().enumerate() {
        if chosen.contains(&index) {
            additions.push(edit);
        } else {
            kept.push(edit);
        }
    }
    let edits: Vec<Edit> = kept
        .iter()
        .map(|e| Edit::new(e.start, e.end, e.after.clone()))
        .collect();
    let text = apply_edits(base, &edits)?;
    let mut reverted: Vec<RevertedChange> = outcome
        .reverted
        .into_iter()
        .chain(additions.into_iter().map(reverted_change))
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
        reason: RevertReason::KanjiAdded,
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

    #[test]
    fn an_outcome_that_was_not_filtered_is_left_alone() {
        // 空・付け足しありの結果は選り分けていないので、漢字を足す変更が入っていても触らない
        for status in [Stage2Status::Empty, Stage2Status::Wrapped] {
            let outcome = Stage2Outcome {
                status,
                text: "前置き。駅まで歩く。".to_string(),
                kept: vec![edit(0, 2, "えき", "駅")],
                reverted: Vec::new(),
            };
            let same = revert_kanji_additions("えきまで歩く。", outcome.clone()).expect("戻す");
            assert_eq!(same, outcome);
        }
    }

    #[test]
    fn only_edits_without_kanji_before_and_with_kanji_after_add_kanji() {
        assert!(adds_kanji(&edit(0, 1, "あ", "合")));
        assert!(adds_kanji(&edit(4, 4, "", "当")));
        assert!(!adds_kanji(&edit(0, 1, "わ", "は")));
        assert!(!adds_kanji(&edit(3, 4, "本", "ほん")));
        assert!(!adds_kanji(&edit(3, 4, "本", "")));
        // 両側に漢字がある変更は絞り込みが戻すもので、ここでは見ない
        assert!(!adds_kanji(&edit(4, 5, "議", "儀")));
    }

    #[test]
    fn a_partner_removes_a_kanji_that_the_addition_added() {
        let addition = edit(0, 0, "", "山と");
        assert!(removes_added_kanji(&addition, &edit(1, 3, "と山", "")));
        assert!(removes_added_kanji(&addition, &edit(2, 3, "山", "やま")));
        // 消した字が仮名だけ・足した漢字と違う漢字なら、組ではない
        assert!(!removes_added_kanji(&addition, &edit(1, 2, "と", "")));
        assert!(!removes_added_kanji(&addition, &edit(2, 3, "海", "")));
    }
}
