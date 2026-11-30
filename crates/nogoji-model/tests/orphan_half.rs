//! 段階2 の1つの書き換えが差分で2か所に割れ、片方だけが戻って行が壊れるのを防ぐ（Rust だけの処理。Python に対応するものはない）。
//! 字数の上限（`too_large`）か漢字を足す変更（`kanji_added`）で戻った変更の、同じ行ですぐ隣（間が1字以内）に残った
//! 仮名だけの変更も戻す（理由は `partner_reverted`）。文はすべてこの試験のために作ったもの。

use nogoji_core::{RevertReason, Span, Stage2Outcome, Stage2Status};
use nogoji_model::pipeline::{finish, finish_protecting};

fn reasons(outcome: &Stage2Outcome) -> Vec<RevertReason> {
    outcome.reverted.iter().map(|r| r.reason).collect()
}

fn kept(outcome: &Stage2Outcome) -> Vec<(usize, usize, &str, &str)> {
    outcome
        .kept
        .iter()
        .map(|e| (e.start, e.end, e.before.as_str(), e.after.as_str()))
        .collect()
}

#[test]
fn the_reason_has_a_snake_case_name() {
    assert_eq!(RevertReason::PartnerReverted.as_str(), "partner_reverted");
    let json = serde_json::to_string(&RevertReason::PartnerReverted).expect("書き出す");
    assert_eq!(json, "\"partner_reverted\"");
}

#[test]
fn the_other_half_of_a_too_large_rewrite_is_put_back() {
    // 段階2 は「kうい」を「このよ」に、「いう」を「な」に書いた。前の半分は字数の上限で戻るので、後の半分も戻す
    for (base, stage2) in [
        ("会議はkういう流れになります。", "会議はこのような流れになります。"),
        ("kういう文章は書き換えられる", "このような文章は書き換えられる"),
        ("dういう話でしょうか。", "どのような話でしょうか。"),
        ("明日はkうえんで遊びます。", "明日はけんこうで遊びます。"),
    ] {
        let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
        assert_eq!(outcome.status, Stage2Status::Filtered, "{base} → {stage2}");
        assert_eq!(final_text, base, "{base} → {stage2}");
        assert!(outcome.kept.is_empty(), "{base} → {stage2}: {:?}", outcome.kept);
        assert_eq!(
            reasons(&outcome),
            vec![RevertReason::TooLarge, RevertReason::PartnerReverted],
            "{base} → {stage2}: {:?}",
            outcome.reverted
        );
    }
}

#[test]
fn the_other_half_of_a_kanji_added_rewrite_is_put_back() {
    // 「すこ→少」は漢字を足すので戻る。1字あけて残った挿入「しか」も戻す
    let base = "まだ決めていないので、もうすこしかんがえます。";
    let (outcome, final_text) = finish(base, "まだ決めていないので、もう少ししかかんがえます。").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty(), "{:?}", outcome.kept);
    assert_eq!(
        reasons(&outcome),
        vec![RevertReason::KanjiAdded, RevertReason::PartnerReverted],
        "{:?}",
        outcome.reverted
    );
}

#[test]
fn a_half_with_latin_letters_is_kept() {
    // 「いちど→一度」は上限で戻るが、1字あけた「m→も」は英字を含むので残す（正しい直し）
    let base = "mういちど見てもらえますか。";
    let (outcome, final_text) = finish(base, "もう一度見てもらえますか。").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "もういちど見てもらえますか。");
    assert_eq!(kept(&outcome), vec![(0, 1, "m", "も")]);
    assert_eq!(reasons(&outcome), vec![RevertReason::TooLarge]);
}

#[test]
fn a_kana_edit_two_characters_away_is_kept() {
    // 「わ→は」と上限で戻る「k→このよ」の間は2字（また）。離れているので残す
    let base = "それわまたkういう話です。";
    let (outcome, final_text) = finish(base, "それはまたこのような話です。").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "それはまたkういう話です。");
    assert_eq!(kept(&outcome), vec![(2, 3, "わ", "は")]);
    assert_eq!(
        reasons(&outcome),
        vec![RevertReason::TooLarge, RevertReason::PartnerReverted]
    );
}

#[test]
fn a_kana_edit_one_character_away_is_put_back() {
    // 上と同じ形で、間が1字（ま）なら戻す
    let base = "それわまkういう話です。";
    let (outcome, final_text) = finish(base, "それはまこのような話です。").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty(), "{:?}", outcome.kept);
}

#[test]
fn nothing_changes_without_a_too_large_or_kanji_added_revert() {
    // 戻した変更がなければ、1字あけて隣り合う仮名の直し（わ→は、あ→た）はどちらも残す
    let base = "それわまあいいか";
    let (outcome, final_text) = finish(base, "それはまたいいか").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert!(outcome.reverted.is_empty(), "{:?}", outcome.reverted);
    assert_eq!(kept(&outcome), vec![(2, 3, "わ", "は"), (4, 5, "あ", "た")]);
    assert_eq!(final_text, "それはまたいいか");
}

#[test]
fn a_romaji_fixed_revert_does_not_put_back_its_neighbour() {
    // 「わ→が」は romaji の窓（あめ）に接して戻る（romaji_fixed）。1字あけた「る→り」は残す（戻す理由に入らない）
    let base = "あめわふるそうだ";
    let protected = [Span::new(0, 2)];
    let (outcome, final_text) = finish_protecting(base, "あめがふりそうだ", &protected).expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "あめわふりそうだ");
    assert_eq!(kept(&outcome), vec![(4, 5, "る", "り")]);
    assert_eq!(reasons(&outcome), vec![RevertReason::RomajiFixed]);
}

fn reverted_list(outcome: &Stage2Outcome) -> Vec<(usize, usize, &str, &str, RevertReason)> {
    outcome
        .reverted
        .iter()
        .map(|r| (r.start, r.end, r.before.as_str(), r.after.as_str(), r.reason))
        .collect()
}

#[test]
fn kana_edits_one_character_before_and_after_the_trigger_are_both_put_back() {
    // 「k→このよ」の1字前（わ→は。間は「本」）と1字後（いう→な。間は「う」）を戻し、離れた「よ→だ」は残す
    let base = "あれわ本kういう話よね";
    let (outcome, final_text) = finish(base, "あれは本このような話だね").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "あれわ本kういう話だね");
    assert_eq!(outcome.text, final_text);
    assert_eq!(kept(&outcome), vec![(9, 10, "よ", "だ")]);
    assert_eq!(
        reverted_list(&outcome),
        vec![
            (2, 3, "わ", "は", RevertReason::PartnerReverted),
            (4, 5, "k", "このよ", RevertReason::TooLarge),
            (6, 8, "いう", "な", RevertReason::PartnerReverted),
        ]
    );
}

#[test]
fn a_kana_edit_between_two_triggers_is_put_back_once() {
    // 「わ→は」は、上限で戻る「kう→このよ」と「dう→どのよ」の両方の隣。戻すのは1回だけ
    let base = "kう本わ紙dうだ";
    let (outcome, final_text) = finish(base, "このよ本は紙どのよだ").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty());
    assert_eq!(
        reverted_list(&outcome),
        vec![
            (0, 2, "kう", "このよ", RevertReason::TooLarge),
            (3, 4, "わ", "は", RevertReason::PartnerReverted),
            (5, 7, "dう", "どのよ", RevertReason::TooLarge),
        ]
    );
}

#[test]
fn a_trigger_that_adds_a_line_break_puts_back_its_neighbours() {
    // 「abc→あ\nあ」は改行を足すので、触れる行のどれにもあるとみなす（`group_by_line`）。両隣の仮名の直しを戻す
    let base = "これわ本abc紙お読む";
    let (outcome, final_text) = finish(base, "これは本あ\nあ紙を読む").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert_eq!(
        reasons(&outcome),
        vec![
            RevertReason::PartnerReverted,
            RevertReason::TooLarge,
            RevertReason::PartnerReverted
        ]
    );
}

#[test]
fn triggers_on_two_lines_put_back_the_neighbours_on_each_line() {
    // 段階2 は2行にまたがる「abc\ndef→ああ」を書いたが、差分は改行を残して行ごとの2つの変更に割る。
    // どちらも上限で戻り、それぞれの行の隣の仮名の直し（1行目の「わ→は」、2行目の「お→を」）を戻す
    let base = "これわ本abc\ndef紙お読む";
    let (outcome, final_text) = finish(base, "これは本ああ紙を読む").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert_eq!(
        reverted_list(&outcome),
        vec![
            (2, 3, "わ", "は", RevertReason::PartnerReverted),
            (4, 7, "abc", "ああ", RevertReason::TooLarge),
            (8, 11, "def", "", RevertReason::TooLarge),
            (12, 13, "お", "を", RevertReason::PartnerReverted),
        ]
    );
}

#[test]
fn a_partial_revert_keeps_the_other_edits_in_order() {
    // 「わ→は」と「お→を」は離れているので残し、「いう→な」だけを戻す。残した変更の順と文が合っている
    let base = "それわまたkういう話お聞く";
    let (outcome, final_text) = finish(base, "それはまたこのような話を聞く").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "それはまたkういう話を聞く");
    assert_eq!(outcome.text, final_text);
    assert_eq!(kept(&outcome), vec![(2, 3, "わ", "は"), (10, 11, "お", "を")]);
    assert_eq!(
        reasons(&outcome),
        vec![RevertReason::TooLarge, RevertReason::PartnerReverted]
    );
}

#[test]
fn a_katakana_half_with_a_long_vowel_mark_is_put_back() {
    // 「abc→ー」は上限で戻る。1字前の挿入「ー」（片仮名の長音記号）も仮名とみなして戻す
    let base = "このコヒabcです";
    let (outcome, final_text) = finish(base, "このコーヒーです").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, base);
    assert_eq!(
        reverted_list(&outcome),
        vec![
            (3, 3, "", "ー", RevertReason::PartnerReverted),
            (4, 7, "abc", "ー", RevertReason::TooLarge),
        ]
    );
}

#[test]
fn a_protected_revert_does_not_put_back_its_neighbour() {
    // URL の中の変更（protected）で戻った隣の「を」の削除は、きっかけでないので残る（行は壊れたまま。理由を広げていない）
    let base = "見て https://example.com/abc を開く";
    let (outcome, final_text) = finish(base, "見て https://example.com/abd お開く").expect("絞り込み");
    assert_eq!(outcome.status, Stage2Status::Filtered);
    assert_eq!(final_text, "見て https://example.com/abc 開く");
    assert_eq!(kept(&outcome), vec![(27, 28, "を", "")]);
    assert_eq!(reasons(&outcome), vec![RevertReason::Protected]);
}

#[test]
fn the_reported_sentences_come_out_as_expected() {
    // 利用者から届いた形そのまま。上の3つは書き換えの半分だけが残っていたもの（元の行に戻す）。
    // 最後の1つは「m→も」を残すのが正しいもの
    for (base, stage2, expected) in [
        (
            "会議はkういう流れになります。",
            "会議はこのような流れになります。",
            "会議はkういう流れになります。",
        ),
        (
            "明日はkうえんに行きます。",
            "明日はけんこうに行きます。",
            "明日はkうえんに行きます。",
        ),
        (
            "まだよくわかっていないので、もうすこしかんがえます。",
            "まだよくわかっていないので、もう少ししかかんがえます。",
            "まだよくわかっていないので、もうすこしかんがえます。",
        ),
        (
            "mういちど確認してもらえますか。",
            "もう一度確認してもらえますか。",
            "もういちど確認してもらえますか。",
        ),
    ] {
        let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
        assert_eq!(outcome.status, Stage2Status::Filtered, "{base} → {stage2}");
        assert_eq!(final_text, expected, "{base} → {stage2}: {:?}", outcome.reverted);
    }
}
