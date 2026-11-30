//! 絞り込みの後: 段階2 が、漢字の隣から漢字を消しただけの変更を戻す。**Python に対応する処理はない（Rust だけ）**。
//!
//! 絞り込み（`nogoji_core::final_output`）が戻すのは、両側（元の表記と置き換え）に漢字がある変更だけなので、
//! 漢字を1字消すだけの変更は通ってしまう。段階2 は、漢字2字の語の片方を消すことがある（例: 「会議室」→「会室」）。
//! 同じ1字が続いている（打ち間違いで2回打った。例: 「会議議室」→「会議室」）ときの削除は残す。
//! 段階2 の残した変更のどれかが漢字を足す（挿入・置き換え。距離は問わない）ときは、どの削除も戻さない
//! （漢字の入れ替え・移動を、差分が「漢字を足す変更」と「削除」に割ったもの。例: 「議会室」→「会議室」）。
//! ただしパイプラインでは、この処理の前に漢字を足す変更を戻す（`kanji_addition`）ので、**この守りはパイプラインでは決して効かない**。
//! 漢字の移動は、組の2つの半分を `kanji_addition` が戻す。守りは、この処理だけを呼んだときのために残す。
//! 仮名だけを足す変更や、ほかの削除があっても、削除は戻す。

use nogoji_core::{
    apply_edits, has_kanji, is_kanji, Edit, KeptEdit, RevertReason, RevertedChange, Stage2Outcome, Stage2Status,
};

use crate::error::ProofreadError;

/// 消した字が、すべてすぐ前かすぐ後の1字と同じか（同じ字を続けて打った跡。例: 「議議」→「議」「議議議」→「議」）。
///
/// 2字以上の並びの繰り返し（例: 「一人一人」）は語のことがあるので、跡とみなさない。
fn repeats_a_neighbour(base: &[char], start: usize, end: usize) -> bool {
    let previous = start.checked_sub(1).and_then(|i| base.get(i));
    let next = base.get(end);
    [previous, next]
        .into_iter()
        .flatten()
        .any(|neighbour| base[start..end].iter().all(|ch| ch == neighbour))
}

/// 漢字の削除 `edit` が、戻す形か（置き換えが空・消した字がすべて漢字・すぐ前かすぐ後が漢字・同じ字の繰り返しでない）。
/// ほかの変更は見ない（漢字を足す変更が残っているかは `revert_kanji_deletions` が確かめる）。
fn reverts_kanji_deletion(base: &[char], edit: &KeptEdit) -> bool {
    let (start, end) = (edit.start, edit.end);
    if !edit.after.is_empty() || start >= end || end > base.len() {
        return false;
    }
    let previous = start.checked_sub(1).and_then(|i| base.get(i));
    let next = base.get(end);
    base[start..end].iter().all(|&ch| is_kanji(ch))
        && [previous, next].into_iter().flatten().any(|&ch| is_kanji(ch))
        && !repeats_a_neighbour(base, start, end)
}

fn reverted_change(edit: KeptEdit) -> RevertedChange {
    RevertedChange {
        start: edit.start,
        end: edit.end,
        before: edit.before,
        after: edit.after,
        reason: RevertReason::KanjiDeleted,
    }
}

/// 絞り込みの結果 `outcome`（`base` を段階2 に渡したもの）から、漢字の削除（`reverts_kanji_deletion`）を戻した結果。
/// 残した変更のどれかが漢字を足す（置き換えに漢字がある）なら、どの削除も戻さない。漢字の入れ替えや移動
/// （例: 「議会」→「会議」「資料会議」→「会議資料」）は、差分では漢字を足す変更と削除に割れ、二つは離れていることもある。
/// そのときの削除は移動の半分なので、戻すと字が増える。削除（置き換えが空）と仮名だけを足す変更は、削除を守らない。
/// パイプラインは先に漢字を足す変更を戻す（`kanji_addition`）ので、パイプラインから呼ぶと、この守りは決して効かない。
///
/// 戻した変更は `reverted` に `RevertReason::KanjiDeleted` で足す。選り分けていない結果（空・付け足しあり）はそのまま。
pub(crate) fn revert_kanji_deletions(base: &str, outcome: Stage2Outcome) -> Result<Stage2Outcome, ProofreadError> {
    if outcome.status != Stage2Status::Filtered {
        return Ok(outcome);
    }
    // 漢字を足す変更（挿入・置き換え。どこにあっても）があれば、漢字の移動の半分かもしれないので、どの削除も戻さない。
    // パイプラインでは漢字を足す変更を先に戻すので、ここは通らない
    if outcome.kept.iter().any(|edit| has_kanji(&edit.after)) {
        return Ok(outcome);
    }
    let chars: Vec<char> = base.chars().collect();
    let (deletions, kept): (Vec<KeptEdit>, Vec<KeptEdit>) = outcome
        .kept
        .into_iter()
        .partition(|edit| reverts_kanji_deletion(&chars, edit));
    if deletions.is_empty() {
        return Ok(Stage2Outcome { kept, ..outcome });
    }
    let edits: Vec<Edit> = kept
        .iter()
        .map(|e| Edit::new(e.start, e.end, e.after.clone()))
        .collect();
    let text = apply_edits(base, &edits)?;
    let mut reverted: Vec<RevertedChange> = outcome
        .reverted
        .into_iter()
        .chain(deletions.into_iter().map(reverted_change))
        .collect();
    reverted.sort_by_key(|change| (change.start, change.end));
    Ok(Stage2Outcome {
        status: outcome.status,
        text,
        kept,
        reverted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deletion(text: &str, start: usize, end: usize) -> bool {
        let base: Vec<char> = text.chars().collect();
        let before: String = base[start..end].iter().collect();
        let edit = KeptEdit {
            start,
            end,
            before,
            after: String::new(),
        };
        reverts_kanji_deletion(&base, &edit)
    }

    #[test]
    fn a_kanji_deleted_between_kanji_is_reverted() {
        // 「会議室」の「議」
        assert!(deletion("来週の会議室を使う。", 4, 5));
    }

    #[test]
    fn a_kanji_deleted_next_to_a_kanji_on_one_side_only_is_reverted() {
        // 前だけ漢字（「会議を」の「議」）、後だけ漢字（文頭の「議会」の「議」）
        assert!(deletion("会議を開く。", 1, 2));
        assert!(deletion("議会が開く。", 0, 1));
    }

    #[test]
    fn two_kanji_deleted_next_to_a_kanji_are_reverted() {
        assert!(deletion("大会議室を使う。", 1, 3));
    }

    #[test]
    fn a_kanji_with_kana_on_both_sides_is_kept() {
        assert!(!deletion("これは本です。", 3, 4));
    }

    #[test]
    fn a_doubled_kanji_is_kept() {
        // 前と同じ字・後と同じ字のどちらを消しても残す
        assert!(!deletion("会議議室を使う。", 2, 3));
        assert!(!deletion("会議議室を使う。", 1, 2));
        // 同じ字を3回打った跡
        assert!(!deletion("会議議議室を使う。", 2, 4));
    }

    #[test]
    fn a_repeated_sequence_of_different_kanji_is_reverted() {
        // 残すのは同じ1字の繰り返しだけ。「一人一人」「会議会議」の2字の並びは戻す
        assert!(deletion("一人一人に配る。", 2, 4));
        assert!(deletion("会議会議室を使う。", 2, 4));
    }

    #[test]
    fn deleting_something_other_than_kanji_is_kept() {
        assert!(!deletion("会議のの室を使う。", 2, 3));
        assert!(!deletion("会議x室を使う。", 2, 3));
        // 漢字と仮名をいっしょに消すのも、漢字だけの削除ではない
        assert!(!deletion("会議の室を使う。", 1, 3));
    }

    #[test]
    fn a_kept_edit_that_adds_kanji_still_protects_every_deletion() {
        // パイプラインでは先に漢字を足す変更を戻すので起きないが、守りは残してある
        let base = "来週の議会室を使う。";
        let outcome = Stage2Outcome {
            status: Stage2Status::Filtered,
            text: "来週の会議室を使う。".to_string(),
            kept: vec![
                KeptEdit {
                    start: 3,
                    end: 3,
                    before: String::new(),
                    after: "会".to_string(),
                },
                KeptEdit {
                    start: 4,
                    end: 5,
                    before: "会".to_string(),
                    after: String::new(),
                },
            ],
            reverted: Vec::new(),
        };
        let same = revert_kanji_deletions(base, outcome.clone()).expect("戻す");
        assert_eq!(same, outcome);
    }

    #[test]
    fn a_replacement_is_left_to_the_filter() {
        let base: Vec<char> = "来週の会議室を使う。".chars().collect();
        let edit = KeptEdit {
            start: 4,
            end: 5,
            before: "議".to_string(),
            after: "儀".to_string(),
        };
        assert!(!reverts_kanji_deletion(&base, &edit));
        let insertion = KeptEdit {
            start: 4,
            end: 4,
            before: String::new(),
            after: "議".to_string(),
        };
        assert!(!reverts_kanji_deletion(&base, &insertion));
    }
}
