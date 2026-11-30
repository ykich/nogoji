//! 絞り込みの後に、段階2 が漢字を足した変更（元の表記に漢字がなく、置き換えに漢字がある）を戻す
//! （Rust だけの処理。Python に対応するものはない）。文はすべてこの試験のために作ったもの。

use nogoji_core::{RevertReason, RevertedChange, Span};
use nogoji_model::pipeline::{finish, finish_protecting};

fn added(start: usize, end: usize, before: &str, after: &str) -> RevertedChange {
    RevertedChange {
        start,
        end,
        before: before.to_string(),
        after: after.to_string(),
        reason: RevertReason::KanjiAdded,
    }
}

fn reasons(reverted: &[RevertedChange]) -> Vec<RevertReason> {
    reverted.iter().map(|r| r.reason).collect()
}

#[test]
fn a_kana_to_kanji_replacement_is_put_back() {
    let base = "金額であっているか";
    let (outcome, final_text) = finish(base, "金額で合っているか").expect("絞り込み");
    assert_eq!(final_text, base);
    assert_eq!(outcome.text, base);
    assert!(outcome.kept.is_empty());
    assert_eq!(outcome.reverted, vec![added(3, 4, "あ", "合")]);
    assert_eq!(RevertReason::KanjiAdded.as_str(), "kanji_added");
}

#[test]
fn other_kana_to_kanji_replacements_are_put_back() {
    for (base, stage2) in [
        ("えきまで歩く。", "駅まで歩く。"),
        ("今日もおつかれさま。", "今日もお疲れさま。"),
    ] {
        let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
        assert_eq!(final_text, base, "{base} → {stage2}");
        assert_eq!(
            reasons(&outcome.reverted),
            vec![RevertReason::KanjiAdded],
            "{base} → {stage2}"
        );
    }
}

#[test]
fn an_insertion_with_kanji_is_put_back() {
    let base = "これは本です。";
    let (outcome, final_text) = finish(base, "これは本当です。").expect("絞り込み");
    assert_eq!(final_text, base);
    assert_eq!(outcome.reverted, vec![added(4, 4, "", "当")]);
}

#[test]
fn a_half_kept_rewrite_ends_with_the_base_line() {
    // 段階2 は「いくつか考え」と書いた。「すこし→いくつ」は字数の上限で戻り、「んが→考」だけが残っていた
    let base = "すこしかんがえさせて";
    let (outcome, final_text) = finish(base, "いくつか考えさせて").expect("絞り込み");
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty());
    assert_eq!(
        reasons(&outcome.reverted),
        vec![RevertReason::TooLarge, RevertReason::KanjiAdded]
    );
}

#[test]
fn a_kanji_move_ends_with_the_base_line() {
    // 差分は漢字の挿入（会）と漢字の削除（会）に割れる。挿入を戻し、同じ行で同じ漢字を消した削除も、組として戻す
    let base = "来週の議会室を使う。";
    let (outcome, final_text) = finish(base, "来週の会議室を使う。").expect("絞り込み");
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty());
    assert_eq!(outcome.reverted, vec![added(3, 3, "", "会"), added(4, 5, "会", "")]);
}

#[test]
fn kana_only_edits_are_kept() {
    let (outcome, final_text) = finish("今日わ晴れです。", "今日は晴れです。").expect("絞り込み");
    assert_eq!(final_text, "今日は晴れです。");
    assert!(outcome.reverted.is_empty());
    // 漢字を消して仮名にする変更も、漢字を足さないので残す
    let (outcome, final_text) = finish("これは本です。", "これはほんです。").expect("絞り込み");
    assert_eq!(final_text, "これはほんです。");
    assert!(outcome.reverted.is_empty());
}

#[test]
fn a_kanji_deletion_without_kanji_added_is_unchanged() {
    // 漢字の隣から漢字を消しただけなら、前と同じく漢字の削除として戻る。仮名の間の漢字の削除は残る
    let (outcome, final_text) = finish("来週の会議室を使う。", "来週の会室を使う。").expect("絞り込み");
    assert_eq!(final_text, "来週の会議室を使う。");
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::KanjiDeleted]);
    let (_, final_text) = finish("これは本です。", "これはです。").expect("絞り込み");
    assert_eq!(final_text, "これはです。");
}

#[test]
fn several_edits_in_one_line_keep_their_positions() {
    // 「わ→は」と「お→を」は残し、間の「あ→合」だけを戻す
    let base = "今日わ駅であっているかお見る。";
    let (outcome, final_text) = finish(base, "今日は駅で合っているかを見る。").expect("絞り込み");
    assert_eq!(final_text, "今日は駅であっているかを見る。");
    assert_eq!(outcome.text, final_text);
    let kept: Vec<(usize, usize, &str, &str)> = outcome
        .kept
        .iter()
        .map(|e| (e.start, e.end, e.before.as_str(), e.after.as_str()))
        .collect();
    assert_eq!(kept, vec![(2, 3, "わ", "は"), (11, 12, "お", "を")]);
    assert_eq!(outcome.reverted, vec![added(5, 6, "あ", "合")]);
}

#[test]
fn a_wrapped_output_is_left_alone() {
    // 付け足しのある出力は選り分けていないので、漢字があってもそのまま（アプリは段階2 に渡した文を見せる）
    let base = "えきまで歩く。";
    let stage2 = "以下が修正した文章です。\n駅まで歩く。";
    let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
    assert!(outcome.is_wrapped());
    assert!(outcome.text.contains("駅まで歩く。"));
    assert!(outcome.reverted.is_empty());
    assert_eq!(final_text, base);
}

#[test]
fn a_move_whose_deletion_half_has_kana_ends_with_the_base_line() {
    // 削除の半分に仮名が混ざる移動（例: 挿入「山と」と削除「と山」）。削除の半分は漢字の削除の形ではないが、
    // 挿入した漢字（山）を同じ行で消しているので、挿入と組で戻す
    for (base, stage2) in [
        ("海と山", "山と海"),
        ("読んだ本を", "本を読んだ"),
        ("私は本を", "本を私は"),
    ] {
        let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
        assert_eq!(final_text, base, "{base} → {stage2}");
        assert!(outcome.kept.is_empty(), "{base} → {stage2}");
        assert!(
            outcome.reverted.iter().all(|r| r.reason == RevertReason::KanjiAdded),
            "{base} → {stage2}"
        );
    }
}

#[test]
fn a_kana_fix_in_the_same_line_as_a_move_is_kept() {
    // 移動の2つの半分だけを戻し、同じ行の関係のない仮名の直し（お→よ）は残す
    let (outcome, final_text) = finish("海と山へ行くお。", "山と海へ行くよ。").expect("絞り込み");
    assert_eq!(final_text, "海と山へ行くよ。");
    assert_eq!(outcome.kept.len(), 1);
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::KanjiAdded; 2]);
}

#[test]
fn a_move_in_one_line_does_not_revert_edits_in_another_line() {
    // 2行目の「山→やま」も「山」を消すが、行が違うので、1行目の移動と組にしない
    let base = "海と山へ行く。\n山を見る。";
    let (outcome, final_text) = finish(base, "山と海へ行く。\nやまを見る。").expect("絞り込み");
    assert_eq!(final_text, "海と山へ行く。\nやまを見る。");
    let kept: Vec<(&str, &str)> = outcome
        .kept
        .iter()
        .map(|e| (e.before.as_str(), e.after.as_str()))
        .collect();
    assert_eq!(kept, vec![("山", "やま")]);
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::KanjiAdded; 2]);
}

#[test]
fn known_limit_a_doubled_kanji_fix_in_the_same_line_is_reverted_with_the_pair() {
    // わかっていて残している限界: 「山山→山」は同じ字を続けて打った跡を消す直しだが、足した「山」と同じ字なので、
    // 移動の半分と見分けられず、組として一緒に戻る。行は元のまま
    let base = "やまへ行く。山山が見える。";
    let (outcome, final_text) = finish(base, "山へ行く。山が見える。").expect("絞り込み");
    assert_eq!(final_text, base);
    assert!(outcome.kept.is_empty());
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::KanjiAdded; 2]);
}

#[test]
fn a_move_next_to_the_same_kanji_ends_with_the_base_line() {
    // 消した1字のすぐ隣に同じ字がある移動。跡を消す直しに見えても、足した漢字と組で戻す（漢字が1字なくならない）
    for (base, stage2) in [("議会会館に行く。", "会議会館に行く。"), ("日本人人口", "人日本人口")]
    {
        let (outcome, final_text) = finish(base, stage2).expect("絞り込み");
        assert_eq!(final_text, base, "{base} → {stage2}");
        assert!(outcome.kept.is_empty(), "{base} → {stage2}");
        assert!(
            outcome.reverted.iter().all(|r| r.reason == RevertReason::KanjiAdded),
            "{base} → {stage2}"
        );
    }
}

#[test]
fn known_limit_a_pair_whose_kanji_half_was_reverted_as_too_large_is_half_applied() {
    // わかっていて残している限界（あとで直す）: 漢字を足す半分（わ→は山と）を、絞り込みが先に字数の上限で戻すと、
    // 組を探さない。削除の半分（と山）だけが残る
    let (outcome, final_text) = finish("今日わ海と山へ行く。", "今日は山と海へ行く。").expect("絞り込み");
    assert_eq!(final_text, "今日わ海へ行く。");
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::TooLarge]);
}

#[test]
fn known_limit_a_pair_whose_kanji_half_was_reverted_by_the_romaji_window_is_half_applied() {
    // わかっていて残している限界（あとで直す）: 漢字を足す半分（山と）が romaji の窓に接して先に戻ると、組を探さない
    let (outcome, final_text) = finish_protecting("海と山へ", "山と海へ", &[Span::new(0, 0)]).expect("絞り込み");
    assert_eq!(final_text, "海へ");
    assert_eq!(reasons(&outcome.reverted), vec![RevertReason::RomajiFixed]);
}

#[test]
fn known_limit_a_move_across_lines_is_half_applied() {
    // わかっていて残している限界（あとで直す）: 組は同じ行の中だけで探す。2行にまたがる移動は、漢字を足す半分（1行目の
    // 挿入「山と」）だけが戻り、2行目の削除の半分（山）は残る。1行目の「と」の削除は、戻った挿入のすぐ隣の仮名だけの
    // 変更なので、半分だけ残った書き換えのもう半分として戻る（`orphan_half`。理由は `PartnerReverted`）
    let (outcome, final_text) = finish("海と\n山へ", "山と\n海へ").expect("絞り込み");
    assert_eq!(final_text, "海と\nへ");
    assert_eq!(
        reasons(&outcome.reverted),
        vec![RevertReason::KanjiAdded, RevertReason::PartnerReverted]
    );
}
