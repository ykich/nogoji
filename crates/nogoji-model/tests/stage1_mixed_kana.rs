//! 段階1 の、平仮名から片仮名に切り替わったまま残った語を直す確認（Rust だけの処理。Python に対応するものはない）を、
//! 偽物のモデルで確かめる。文はすべてこの試験のために作ったもの。

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use common::{FakeAnalyzer, FakeZenz};
use nogoji_model::stage1::run_stage1;
use nogoji_model::ProofreadError;

/// 「説明」を打つ途中で片仮名に切り替わり、「せつ」と「メイ」に割れた文。直した「説明」は辞書にある。
const WORDS: &[(&str, &str)] = &[
    ("今日", "キョウ"),
    ("は", "ハ"),
    ("せつ", "セツ"),
    ("メイ", "メイ"),
    ("する", "スル"),
    ("。", "。"),
    ("説明", "セツメイ"),
];
const SENTENCE: &str = "今日はせつメイする。";
const FIXED: &str = "今日は説明する。";

/// 読み「セツメイ」で `output` を出す zenz。語単位の余裕は 11.9（混ざった並びの表記は −12）、文単位の余裕は `sentence_gain`。
/// 短い並び「つメイ」の表記も確率が低い（−12。ビームの候補はない）。長い並び「はせつメイ」の表記は確率が高い（既定の −0.1）ので、
/// 候補を探さない。
fn zenz_converting(output: &str, fixed: &str, sentence_gain: f64) -> FakeZenz {
    let mut scores = HashMap::new();
    scores.insert("つメイ".to_string(), -12.0);
    scores.insert("せつメイ".to_string(), -12.0);
    scores.insert(SENTENCE.to_string(), -30.0);
    scores.insert(fixed.to_string(), -30.0 + sentence_gain);
    let mut beams = HashMap::new();
    beams.insert("セツメイ".to_string(), vec![(output.to_string(), -0.1)]);
    FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    }
}

fn never_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn a_word_left_half_in_katakana_is_converted_with_its_reading() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert_eq!(output.edits.len(), 1);
    let edit = &output.edits[0];
    assert_eq!(
        (edit.start, edit.end, edit.before.as_str(), edit.after.as_str()),
        (3, 7, "せつメイ", "説明")
    );
    assert_eq!(edit.margin, 10.0);
    // 記録は、ほかの段の記録とは別に残す（前に付ける平仮名の長さごとに1件）
    let originals: Vec<&str> = output
        .mixed_kana_candidates
        .iter()
        .map(|c| c.original.as_str())
        .collect();
    assert_eq!(originals, vec!["つメイ", "せつメイ", "はせつメイ"]);
    let chosen = &output.mixed_kana_candidates[1];
    assert_eq!(chosen.alternative.as_deref(), Some("説明"));
    assert_eq!((chosen.margin, chosen.sentence_margin), (Some(11.9), Some(10.0)));
    assert!(output.candidates.iter().all(|c| c.original != "せつメイ"));
}

#[test]
fn the_reading_of_a_hiragana_piece_missing_from_the_dictionary_is_compared_in_katakana() {
    // 「せつ」が辞書にない（偽の解析器は1字ずつの語にし、読みは表記の平仮名のまま）。元の文の読みは「キョウハせつメイスル。」、
    // 直した文の読みは「キョウハセツメイスル。」。平仮名を片仮名にそろえれば同じ読み
    let words: Vec<(&str, &str)> = WORDS
        .iter()
        .copied()
        .filter(|(surface, _)| *surface != "せつ")
        .collect();
    let analyzer = FakeAnalyzer::new(&words);
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    let chosen = output
        .mixed_kana_candidates
        .iter()
        .find(|c| c.original == "せつメイ")
        .expect("記録");
    assert_eq!(chosen.same_reading, Some(true));
}

#[test]
fn the_run_is_left_alone_when_the_sentence_margin_is_below_the_threshold() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_converting("説明", FIXED, 2.9);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert!(output.edits.is_empty());
    assert_eq!(output.mixed_kana_candidates[1].sentence_margin, Some(2.9));
}

#[test]
fn an_output_without_kanji_is_not_taken() {
    // 全部を平仮名にした出力は、ここでは直さない（平仮名だけ・片仮名だけの語は対象外）
    let analyzer = FakeAnalyzer::new(&[WORDS, &[("せつめい", "セツメイ")]].concat());
    let mut zenz = zenz_converting("せつめい", "今日はせつめいする。", 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert_eq!(output.mixed_kana_candidates[1].alternative, None);
}

/// 「いえのカギ」の「カギ」はわざと片仮名にした語。読み「イエノカギ」の変換の候補を `beam` の順に出す zenz。
fn zenz_for_key(beam: &[(&str, f64)]) -> FakeZenz {
    let mut scores = HashMap::new();
    // 短い並び（のカギ・えのカギ）の表記も確率が低いことにする（長い並びまで確かめるため）
    for run in ["のカギ", "えのカギ", "いえのカギ"] {
        scores.insert(run.to_string(), -12.0);
    }
    scores.insert("いえのカギ。".to_string(), -30.0);
    scores.insert("家の鍵。".to_string(), -20.0);
    scores.insert("家之鍵。".to_string(), -20.0);
    let mut beams = HashMap::new();
    let hypotheses = beam.iter().map(|(text, score)| (text.to_string(), *score)).collect();
    beams.insert("イエノカギ".to_string(), hypotheses);
    FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    }
}

const KEY_WORDS: &[(&str, &str)] = &[
    ("いえ", "イエ"),
    ("家", "イエ"),
    ("の", "ノ"),
    ("カギ", "カギ"),
    ("鍵", "カギ"),
    ("家之鍵", "イエノカギ"),
    ("。", "。"),
];

#[test]
fn an_output_whose_words_split_exactly_at_the_switch_is_not_taken() {
    // 「家の鍵」は「家の」（イエノ）と「鍵」（カギ）に分かれ、分かれ目が切り替わりの位置（平仮名3字の後）と同じ。
    // 片仮名だけの語「カギ」を漢字にしただけなので取らない（打ち間違いなら、漢字の語が切り替わりをまたぐ）
    let analyzer = FakeAnalyzer::new(KEY_WORDS);
    let mut zenz = zenz_for_key(&[("家の鍵", -0.5)]);
    let output = run_stage1(&mut zenz, &analyzer, "いえのカギ。", &never_cancel()).expect("段階1");
    assert_eq!(output.text, "いえのカギ。");
    let whole = output
        .mixed_kana_candidates
        .iter()
        .find(|c| c.original == "いえのカギ")
        .expect("記録");
    assert_eq!(whole.alternative, None);
    // 漢字の語が切り替わりをまたぐ出力なら、確率が低くても取る（作り物の1語「家之鍵」）
    let mut zenz = zenz_for_key(&[("家の鍵", -0.5), ("家之鍵", -1.0)]);
    let output = run_stage1(&mut zenz, &analyzer, "いえのカギ。", &never_cancel()).expect("段階1");
    assert_eq!(output.text, "家之鍵。");
}

#[test]
fn an_output_whose_word_readings_do_not_add_up_to_the_run_is_not_taken() {
    // 出力の語の読みの字数の合計が、並びの読み（ワタシ）と合わないと、切り替わりの位置を読みで合わせられない。
    // 合わせられない出力は取らない（例: 辞書が「私」をワタクシと読む）
    let analyzer = FakeAnalyzer::new(&[
        ("わた", "ワタ"),
        ("シ", "シ"),
        ("私", "ワタクシ"),
        ("は", "ハ"),
        ("。", "。"),
    ]);
    let mut scores = HashMap::new();
    scores.insert("たシ".to_string(), -12.0);
    scores.insert("わたシ".to_string(), -12.0);
    let mut beams = HashMap::new();
    beams.insert("ワタシ".to_string(), vec![("私".to_string(), -0.5)]);
    let mut zenz = FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    };
    let output = run_stage1(&mut zenz, &analyzer, "わたシは。", &never_cancel()).expect("段階1");
    let whole = output
        .mixed_kana_candidates
        .iter()
        .find(|c| c.original == "わたシ")
        .expect("記録");
    assert_eq!(whole.alternative, None);
}

#[test]
fn an_output_that_only_turns_the_katakana_into_hiragana_is_not_taken() {
    // 文末の「ネ」はわざと片仮名にした書き方。前の平仮名だけを漢字にして、片仮名を平仮名に戻した出力は取らない
    // （切り替わりの打ち間違いなら、片仮名の部分も漢字の語の一部になる）
    let analyzer = FakeAnalyzer::new(&[
        ("かわいい", "カワイイ"),
        ("可愛い", "カワイイ"),
        ("ネ", "ネ"),
        ("ね", "ネ"),
        ("。", "。"),
    ]);
    let mut scores = HashMap::new();
    for run in ["いネ", "いいネ", "わいいネ", "かわいいネ"] {
        scores.insert(run.to_string(), -12.0);
    }
    scores.insert("かわいいネ。".to_string(), -30.0);
    scores.insert("可愛いね。".to_string(), -20.0);
    let mut beams = HashMap::new();
    beams.insert("カワイイネ".to_string(), vec![("可愛いね".to_string(), -0.5)]);
    let mut zenz = FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    };
    let output = run_stage1(&mut zenz, &analyzer, "かわいいネ。", &never_cancel()).expect("段階1");
    assert_eq!(output.text, "かわいいネ。");
    let whole = output
        .mixed_kana_candidates
        .iter()
        .find(|c| c.original == "かわいいネ")
        .expect("記録");
    assert_eq!(whole.alternative, None);
}

#[test]
fn an_output_with_another_reading_is_not_taken() {
    let analyzer = FakeAnalyzer::new(&[WORDS, &[("説命", "セツメイシ")]].concat());
    let mut zenz = zenz_converting("説命", "今日は説命する。", 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    // 出力の読み（セツメイシ）の字数が並びの読み（セツメイ）と合わないので、選ぶ前に外す
    assert_eq!(output.mixed_kana_candidates[1].alternative, None);
}

#[test]
fn a_replacement_that_is_a_proper_noun_is_not_taken() {
    let words: Vec<(&str, &str)> = WORDS
        .iter()
        .copied()
        .filter(|(surface, _)| *surface != "説明")
        .collect();
    let analyzer = FakeAnalyzer::new(&words).with_proper_noun("説明", "セツメイ");
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert!(output.mixed_kana_candidates[1].proper_noun);
}

#[test]
fn a_proper_noun_tag_on_the_katakana_half_does_not_block_the_fix() {
    // 辞書にない片仮名を、Sudachi が固有名詞として返すことがある。見るのは置き換えた後の語の品詞
    let words: Vec<(&str, &str)> = WORDS
        .iter()
        .copied()
        .filter(|(surface, _)| *surface != "メイ")
        .collect();
    let analyzer = FakeAnalyzer::new(&words).with_proper_noun("メイ", "メイ");
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert!(!output.mixed_kana_candidates[1].proper_noun);
}

#[test]
fn the_prefix_length_with_the_largest_margin_wins() {
    // 「はせつメイ」→「は説明」も通るが、余裕は「せつメイ」→「説明」（10）より小さい（5）
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    zenz.scores.insert("はせつメイ".to_string(), -6.0);
    zenz.scores.insert("は説明".to_string(), -1.0);
    zenz.beams
        .insert("ハセツメイ".to_string(), vec![("は説明".to_string(), -1.0)]);
    // どちらの置き換えも同じ文（FIXED）になるので、文単位の余裕はどちらも 10。差は語単位の余裕（11.9 と 5）
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert_eq!(output.edits.len(), 1);
    assert_eq!(
        (output.edits[0].before.as_str(), output.edits[0].after.as_str()),
        ("せつメイ", "説明")
    );
    let longer = &output.mixed_kana_candidates[2];
    assert_eq!((longer.margin, longer.sentence_margin), (Some(5.0), Some(10.0)));
}

#[test]
fn cancelling_during_the_mixed_kana_pass_stops_stage1() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    // 最初の並び（つメイ）を確かめたところで旗が立つ。次の並び（せつメイ）は確かめない
    zenz.cancel_on_reading = Some(("ツメイ".to_string(), &CANCEL));
    let result = run_stage1(&mut zenz, &analyzer, SENTENCE, &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    let asked = zenz
        .prompts
        .borrow()
        .iter()
        .any(|p| p.contains("\u{ee00}セツメイ\u{ee01}"));
    assert!(!asked);
}

#[test]
fn a_loanword_after_hiragana_is_not_searched_when_zenz_keeps_it_as_typed() {
    // 外来語「メモ」は、切り替わりの所では確かめるが、zenz が打ったままの表記を高い確率（既定の −0.1）で出すので、
    // 余裕が閾値に届きえず、ビーム探索をしない。前に付ける平仮名の短い並び（でメモ）で自然と分かったら、
    // その切り替わりの長い並び（とでメモ・あとでメモ）は確かめない
    let analyzer = FakeAnalyzer::new(&[("あとで", "アトデ"), ("メモ", "メモ"), ("する", "スル"), ("。", "。")]);
    let mut zenz = FakeZenz::default();
    let output = run_stage1(&mut zenz, &analyzer, "あとでメモする。", &never_cancel()).expect("段階1");
    assert_eq!(output.text, "あとでメモする。");
    let originals: Vec<&str> = output
        .mixed_kana_candidates
        .iter()
        .map(|c| c.original.as_str())
        .collect();
    assert_eq!(originals, vec!["でメモ"]);
    assert_eq!(zenz.prompts.borrow().len(), 1);
    assert!(output
        .mixed_kana_candidates
        .iter()
        .all(|c| c.original_logprob == Some(-0.1) && c.alternative.is_none()));
}

#[test]
fn an_honorific_o_before_a_katakana_dictionary_word_is_never_checked() {
    // 「おススメ」はわざと片仮名にする書き方（接頭辞の「お」＋辞書にある「ススメ」）。zenz に尋ねもしない
    let analyzer = FakeAnalyzer::new(&[("今月", "コンゲツ"), ("の", "ノ"), ("ススメ", "ススメ"), ("。", "。")])
        .with_word("お", "オ", "接頭辞,*,*,*,*,*")
        .with_dictionary_lookup();
    let mut zenz = FakeZenz::default();
    let output = run_stage1(&mut zenz, &analyzer, "今月のおススメ。", &never_cancel()).expect("段階1");
    assert_eq!(output.text, "今月のおススメ。");
    assert!(output.mixed_kana_candidates.is_empty());
    let asked = zenz.prompts.borrow().iter().any(|p| p.contains("ススメ\u{ee01}"));
    assert!(!asked);
}

#[test]
fn the_proper_noun_check_finds_the_replacement_in_a_later_sentence() {
    // 固有名詞を確かめるのは置き換えた語を含む文だけ。2文目でも、置き換えた語の位置で見る
    let words: Vec<(&str, &str)> = WORDS
        .iter()
        .copied()
        .filter(|(surface, _)| *surface != "説明")
        .collect();
    let analyzer = FakeAnalyzer::new(&words).with_proper_noun("説明", "セツメイ");
    let mut zenz = zenz_converting("説明", FIXED, 10.0);
    let text = format!("今日。{SENTENCE}");
    zenz.scores.insert(text.clone(), -30.0);
    let output = run_stage1(&mut zenz, &analyzer, &text, &never_cancel()).expect("段階1");
    assert_eq!(output.text, text);
    let chosen = output
        .mixed_kana_candidates
        .iter()
        .find(|c| c.original == "せつメイ")
        .expect("記録");
    assert_eq!(chosen.alternative.as_deref(), Some("説明"));
    assert!(chosen.proper_noun);
}
