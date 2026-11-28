//! 絞り込みの後に、段階2 が漢字の隣から漢字を消しただけの変更を戻す（Rust だけの処理。Python に対応するものはない）。
//! 文はすべてこの試験のために作ったもの。

use nogoji_core::{RevertReason, RevertedChange, Span};
use nogoji_model::pipeline::{finish, finish_protecting};

fn deleted(start: usize, end: usize, before: &str) -> RevertedChange {
    RevertedChange {
        start,
        end,
        before: before.to_string(),
        after: String::new(),
        reason: RevertReason::KanjiDeleted,
    }
}

#[test]
fn a_kanji_that_stage2_deleted_from_a_word_is_put_back() {
    let (outcome, final_text) = finish("来週の会議室を使う。", "来週の会室を使う。").expect("絞り込み");
    assert_eq!(final_text, "来週の会議室を使う。");
    assert_eq!(outcome.text, "来週の会議室を使う。");
    assert!(outcome.kept.is_empty());
    assert_eq!(outcome.reverted, vec![deleted(4, 5, "議")]);
    assert_eq!(RevertReason::KanjiDeleted.as_str(), "kanji_deleted");
}

#[test]
fn other_stage2_edits_are_kept() {
    let (outcome, final_text) = finish("来週の会議室お使う。", "来週の会室を使う。").expect("絞り込み");
    assert_eq!(final_text, "来週の会議室を使う。");
    assert_eq!(outcome.kept.len(), 1);
    assert_eq!(
        (outcome.kept[0].before.as_str(), outcome.kept[0].after.as_str()),
        ("お", "を")
    );
    assert_eq!(outcome.reverted, vec![deleted(4, 5, "議")]);
}

#[test]
fn a_doubled_kanji_is_still_removed() {
    let (outcome, final_text) = finish("会議議室を使う。", "会議室を使う。").expect("絞り込み");
    assert_eq!(final_text, "会議室を使う。");
    assert!(outcome.reverted.is_empty());
    // 同じ字を3回打った跡
    let (_, tripled) = finish("会議議議室を使う。", "会議室を使う。").expect("絞り込み");
    assert_eq!(tripled, "会議室を使う。");
}

#[test]
fn a_repeated_two_kanji_word_is_put_back() {
    // 同じ字の繰り返しではない（「一人一人」は語）。2字の並びの繰り返しは、打ち間違いとみなさない
    let (outcome, final_text) = finish("一人一人に配る。", "一人に配る。").expect("絞り込み");
    assert_eq!(final_text, "一人一人に配る。");
    assert_eq!(outcome.reverted.len(), 1);
    assert_eq!(outcome.reverted[0].reason, RevertReason::KanjiDeleted);
}

/// 段階2 の出力が、そのまま残る（字の差分が、入れ替えを挿入と削除に割ったもの）。
fn kept_as_is(base: &str, stage2: &str) {
    let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
    assert_eq!(final_text, stage2, "{base} → {stage2}");
    assert!(
        outcome.reverted.iter().all(|r| r.reason != RevertReason::KanjiDeleted),
        "{base} → {stage2}"
    );
}

#[test]
fn a_deletion_is_kept_when_another_kept_edit_adds_kanji() {
    // 漢字を足す変更が残っていれば、どの削除も戻さない。字の並べ替え・入れ替えは、差分では「漢字を足す変更」と
    // 「削除」の2か所になり、削除の半分だけを戻すと字が増える
    kept_as_is("来週の議会室を使う。", "来週の会議室を使う。");
    kept_as_is("会議室を使う。", "議会室を使う。");
    kept_as_is("会議室を使う。", "議事室を使う。");
}

#[test]
fn a_deletion_after_a_replacement_that_brings_the_kanji_is_kept() {
    // 差分は「置き換え（わ→は会）・同じ（議）・削除（会）」になる。削除だけを戻すと字が増える
    kept_as_is("今週わ議会が開く。", "今週は会議が開く。");
    kept_as_is("来週お議会室を使う。", "来週を会議室を使う。");
}

/// 段階2 の出力から、漢字の削除だけを戻した文になる。
fn deletion_reverted(base: &str, stage2: &str, expected: &str) {
    let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
    assert_eq!(final_text, expected, "{base} → {stage2}");
    assert_eq!(
        outcome
            .reverted
            .iter()
            .filter(|r| r.reason == RevertReason::KanjiDeleted)
            .count(),
        1,
        "{base} → {stage2}"
    );
}

#[test]
fn a_kana_insert_next_to_the_deletion_does_not_protect_it() {
    // 仮名を足す変更は、漢字の入れ替えの半分ではない（前の側・後の側）
    deletion_reverted("今日会議室を使う。", "今日は会室を使う。", "今日は会議室を使う。");
    deletion_reverted("会議室使う。", "会室を使う。", "会議室を使う。");
}

#[test]
fn a_deletion_at_the_end_of_the_text_is_reverted() {
    deletion_reverted("来週の会議", "来週の会", "来週の会議");
}

#[test]
fn a_kanji_insert_anywhere_in_the_text_protects_the_deletion() {
    // 削除（議）と挿入（新）は2字離れているが、漢字を足す変更がある文では削除を戻さない
    kept_as_is("会議室で使う。", "会室で新使う。");
}

#[test]
fn a_move_of_kanji_split_into_a_far_insert_and_delete_is_kept() {
    // 2字以上の漢字の移動は、差分では離れた「挿入」と「削除」になる。削除だけを戻すと字が増える
    kept_as_is("資料会議の準備", "会議資料の準備");
    kept_as_is("全部社員が", "社員全部が");
    kept_as_is("会議来週の", "来週の会議");
    kept_as_is("明日東京大阪へ", "明日大阪東京へ");
    kept_as_is("会議室", "室会議");
}

#[test]
fn an_edit_before_an_isolated_deletion_does_not_stop_the_revert() {
    // 「わ→は」は仮名だけの変更なので、削除を守らない（漢字を足す変更だけが守る）。削除だけを戻し、「わ→は」は残す
    let (outcome, final_text) = finish("きょうわ会議室を使う。", "きょうは会室を使う。").expect("絞り込み");
    assert_eq!(final_text, "きょうは会議室を使う。");
    assert_eq!(outcome.reverted, vec![deleted(5, 6, "議")]);
    assert_eq!(outcome.kept.len(), 1);
}

#[test]
fn a_deletion_touching_a_romaji_window_is_recorded_once_as_romaji_fixed() {
    let base = "来週の会議室を使う。";
    let (outcome, final_text) = finish_protecting(base, "来週の会室を使う。", &[Span::new(3, 6)]).expect("絞り込み");
    assert_eq!(final_text, base);
    assert_eq!(outcome.reverted.len(), 1);
    assert_eq!(outcome.reverted[0].reason, RevertReason::RomajiFixed);
}

#[test]
fn a_kanji_between_kana_can_still_be_deleted() {
    let (_, final_text) = finish("これは本です。", "これはです。").expect("絞り込み");
    assert_eq!(final_text, "これはです。");
}

#[test]
fn the_deletion_is_put_back_on_the_romaji_path_too() {
    // romaji 段階が直した窓（離れた所）があっても、同じように戻す
    let base = "来週の会議室を使う。明日";
    let (outcome, final_text) =
        finish_protecting(base, "来週の会室を使う。明日", &[Span::new(10, 12)]).expect("絞り込み");
    assert_eq!(final_text, base);
    assert_eq!(outcome.reverted, vec![deleted(4, 5, "議")]);
}

#[test]
fn two_revertible_deletions_in_one_text_are_both_put_back() {
    let base = "会議室と図書館";
    let (outcome, final_text) = finish(base, "会室と図館").expect("絞り込み");
    assert_eq!(final_text, base);
    assert_eq!(outcome.reverted, vec![deleted(1, 2, "議"), deleted(5, 6, "書")]);
}

#[test]
fn a_romaji_window_touching_only_the_insert_half_puts_the_base_text_back() {
    // 窓は挿入（会）の半分だけに接する。挿入は RomajiFixed で戻り、漢字を足す変更がなくなるので、削除も戻る
    let base = "来週の議会室を使う。";
    let (_, final_text) = finish_protecting(base, "来週の会議室を使う。", &[Span::new(2, 3)]).expect("絞り込み");
    assert_eq!(final_text, base);
}
