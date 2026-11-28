//! 表の外側の仕組み（位置の確かめ・守る範囲・前後の語）の試験。語ごとの試験は tests/kana_style.rs。

use super::*;

/// 表層・読み・品詞（`,` 区切り）から、続けて並べた形態素を作る。
fn morphemes(parts: &[(&str, &str, &str)]) -> Vec<Morpheme> {
    let mut start = 0;
    parts
        .iter()
        .map(|(surface, reading, pos)| {
            let end = start + surface.chars().count();
            let morpheme = Morpheme {
                surface: surface.to_string(),
                reading: reading.to_string(),
                start,
                end,
                pos: pos.split(',').map(str::to_string).collect(),
            };
            start = end;
            morpheme
        })
        .collect()
}

const ADVERB: &str = "副詞,*,*,*,*,*";
const TE: &str = "助詞,接続助詞,*,*,*,*";
const CASE_DE: &str = "助詞,格助詞,*,*,*,*";
const KUDASAI: &str = "動詞,非自立可能,*,*,五段-ラ行,命令形";

fn rewritten(text: &str, parts: &[(&str, &str, &str)]) -> String {
    apply_kana_style(text, &morphemes(parts)).expect("当てはめられる").0
}

#[test]
fn a_word_inside_inline_code_or_a_url_is_left_alone() {
    let parts = [
        ("`", "", "補助記号,一般,*,*,*,*"),
        ("殆ど", "ホトンド", ADVERB),
        ("`", "", "補助記号,一般,*,*,*,*"),
    ];
    assert_eq!(rewritten("`殆ど`", &parts), "`殆ど`");
    let parts = [("殆ど", "ホトンド", ADVERB)];
    assert_eq!(rewritten("殆ど", &parts), "ほとんど");
}

#[test]
fn a_morpheme_whose_position_does_not_match_the_text_is_skipped() {
    // 表層が文の同じ位置の字と違う（解析の後で文が変わった、など）
    let parts = [("殆ど", "ホトンド", ADVERB)];
    assert!(kana_style_edits("他所", &morphemes(&parts)).is_empty());
    // 位置が文の外
    let mut beyond = morphemes(&parts);
    beyond[0].start = 5;
    beyond[0].end = 7;
    assert!(kana_style_edits("殆ど", &beyond).is_empty());
}

#[test]
fn an_auxiliary_needs_the_conjunctive_te_or_de_right_before_it() {
    let after_te = [
        ("書い", "カイ", "動詞,一般,*,*,五段-カ行,連用形-イ音便"),
        ("て", "テ", TE),
        ("下さい", "クダサイ", KUDASAI),
    ];
    assert_eq!(rewritten("書いて下さい", &after_te), "書いてください");
    // 格助詞の「で」の後は補助動詞ではない
    let after_case_de = [
        ("駅", "エキ", "名詞,普通名詞,一般,*,*,*"),
        ("で", "デ", CASE_DE),
        ("下さい", "クダサイ", KUDASAI),
    ];
    assert_eq!(rewritten("駅で下さい", &after_case_de), "駅で下さい");
    // 文の頭（前の語がない）
    assert_eq!(rewritten("下さい", &[("下さい", "クダサイ", KUDASAI)]), "下さい");
}

#[test]
fn the_conjunction_shitagatte_may_follow_a_line_break() {
    let verb = "動詞,一般,*,*,五段-ワア行,連用形-促音便";
    let noun = "名詞,普通名詞,サ変可能,*,*,*";
    let parts = [
        ("\n", "", "空白,*,*,*,*,*"),
        ("従っ", "シタガッ", verb),
        ("て", "テ", TE),
        ("中止", "チュウシ", noun),
    ];
    assert_eq!(rewritten("\n従って中止", &parts), "\nしたがって中止");
    // 改行の前が助詞なら、行を折り返しただけ（動詞の「従って」）
    let parts = [
        ("に", "ニ", "助詞,格助詞,*,*,*,*"),
        ("\n", "", "空白,*,*,*,*,*"),
        ("従っ", "シタガッ", verb),
        ("て", "テ", TE),
        ("中止", "チュウシ", noun),
    ];
    assert_eq!(rewritten("に\n従って中止", &parts), "に\n従って中止");
    // 読点の後は文の頭とみなさない
    let parts = [
        ("、", "、", "補助記号,読点,*,*,*,*"),
        ("従っ", "シタガッ", verb),
        ("て", "テ", TE),
        ("中止", "チュウシ", noun),
    ];
    assert_eq!(rewritten("、従って中止", &parts), "、従って中止");
}

#[test]
fn amari_looks_for_a_negation_only_up_to_the_end_of_the_clause() {
    let amari = ("余り", "アマリ", ADVERB);
    let nai = ("ない", "ナイ", "助動詞,*,*,*,助動詞-ナイ,終止形-一般");
    let comma = ("、", "、", "補助記号,読点,*,*,*,*");
    let iku = ("行か", "イカ", "動詞,非自立可能,*,*,五段-カ行,未然形-一般");
    assert_eq!(rewritten("余り行かない", &[amari, iku, nai]), "あまり行かない");
    assert_eq!(rewritten("余り、行かない", &[amari, comma, iku, nai]), "余り、行かない");
    assert_eq!(rewritten("余り行か", &[amari, iku]), "余り行か");
}

#[test]
fn a_stem_entry_keeps_the_ending_only_when_it_is_hiragana() {
    let verb = "動詞,非自立可能,*,*,上一段-カ行,連用形-一般";
    assert_eq!(
        rewritten(
            "出来た",
            &[
                ("出来", "デキ", verb),
                ("た", "タ", "助動詞,*,*,*,助動詞-タ,終止形-一般")
            ]
        ),
        "できた"
    );
    // 残りに漢字がある（出来上がる）なら別の語
    assert_eq!(
        rewritten(
            "出来上がる",
            &[("出来上がる", "デキアガル", "動詞,一般,*,*,五段-ラ行,終止形-一般")]
        ),
        "出来上がる"
    );
}
