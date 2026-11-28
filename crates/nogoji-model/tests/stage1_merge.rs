//! 段階1 の、隣り合う2語をまとめて再変換する確認（Rust だけの処理。Python に対応するものはない）を、偽物のモデルで確かめる。
//! 文はすべてこの試験のために作ったもの。

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use common::{FakeAnalyzer, FakeZenz};
use nogoji_model::stage1::run_stage1;
use nogoji_model::zenz_text::INPUT_TAG;
use nogoji_model::ProofreadError;

/// 「回」「義」は辞書にあるが「回義」はない（1字ずつに割れる）。直した「会議」は辞書にある。
const WORDS: &[(&str, &str)] = &[
    ("回", "カイ"),
    ("義", "ギ"),
    ("会議", "カイギ"),
    ("に", "ニ"),
    ("出る", "デル"),
    ("。", "。"),
];
const SENTENCE: &str = "回義に出る。";
const FIXED: &str = "会議に出る。";

/// まとめた読み「カイギ」で「会議」を出す zenz。語単位の余裕は 4.5、文単位の余裕は `sentence_gain`。
/// 1字ずつの語（回・義）の表記は確率が高い（既定の −0.1）ので、語ごとの確認は候補を探さない。
fn zenz_preferring_merged(sentence_gain: f64) -> FakeZenz {
    let mut scores = HashMap::new();
    scores.insert("回義".to_string(), -5.0);
    scores.insert(SENTENCE.to_string(), -10.0);
    scores.insert(FIXED.to_string(), -10.0 + sentence_gain);
    let mut beams = HashMap::new();
    beams.insert(
        "カイギ".to_string(),
        vec![("会議".to_string(), -0.5), ("回義".to_string(), -5.0)],
    );
    FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    }
}

fn never_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn asked_reading(zenz: &FakeZenz, reading: &str) -> bool {
    let needle = format!("{INPUT_TAG}{reading}\u{ee01}");
    zenz.prompts.borrow().iter().any(|prompt| prompt.ends_with(&needle))
}

#[test]
fn two_single_kanji_words_are_reconverted_together_with_the_joined_reading() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_merged(4.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert_eq!(output.edits.len(), 1);
    let edit = &output.edits[0];
    assert_eq!(
        (edit.start, edit.end, edit.before.as_str(), edit.after.as_str()),
        (0, 2, "回義", "会議")
    );
    assert_eq!(edit.margin, 4.0);
    // 語ごとの記録は1語ずつのまま。まとめた組の記録は別に残す
    assert!(output.candidates.iter().all(|c| c.original != "回義"));
    assert_eq!(output.merged_candidates.len(), 1);
    assert_eq!(output.merged_candidates[0].original, "回義");
    assert_eq!(output.merged_candidates[0].margin, Some(4.5));
}

#[test]
fn the_merged_pair_is_not_changed_when_the_sentence_margin_is_below_the_threshold() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_merged(2.9);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert!(output.edits.is_empty());
    assert_eq!(output.merged_candidates[0].sentence_margin, Some(2.9));
}

#[test]
fn a_pair_with_a_proper_noun_is_not_changed() {
    let words: Vec<(&str, &str)> = WORDS.iter().copied().filter(|(surface, _)| *surface != "義").collect();
    let analyzer = FakeAnalyzer::new(&words).with_proper_noun("義", "ギ");
    let mut zenz = zenz_preferring_merged(4.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert!(output.merged_candidates[0].proper_noun);
}

#[test]
fn a_pair_is_not_checked_when_the_per_word_pass_changed_one_of_its_words() {
    let mut words = WORDS.to_vec();
    words.push(("儀", "ギ"));
    let analyzer = FakeAnalyzer::new(&words);
    let mut zenz = zenz_preferring_merged(4.0);
    // 語ごとの確認が「義」を「儀」に変える（語単位の余裕 4、文単位の余裕 4）
    zenz.scores.insert("義".to_string(), -5.0);
    zenz.scores.insert("回儀に出る。".to_string(), -6.0);
    zenz.beams.insert("ギ".to_string(), vec![("儀".to_string(), -1.0)]);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, "回儀に出る。");
    assert!(output.merged_candidates.is_empty());
    assert!(!asked_reading(&zenz, "カイギ"));
}

#[test]
fn a_correct_sentence_is_left_alone() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_merged(4.0);
    let output = run_stage1(&mut zenz, &analyzer, FIXED, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert!(output.merged_candidates.is_empty());
}

#[test]
fn cancelling_during_the_merged_pass_stops_stage1() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_merged(4.0);
    // 語ごとの確認の最後の語（出る）で旗が立つ。次に確かめるのは、まとめた組
    zenz.cancel_on_reading = Some(("デル".to_string(), &CANCEL));
    let result = run_stage1(&mut zenz, &analyzer, SENTENCE, &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    assert!(!asked_reading(&zenz, "カイギ"));
}

/// 1字の漢字が3つ続く文（回・義・室）。前の「甲」は語ごとの確認で「高」に変わる（読みは同じコウ）。
/// 「回義→会議」は余裕が大きいが、「高」と並ぶと「高会」（コウエ）になって読みが変わる。「義室→議室」は読みが変わらない。
const THREE_WORDS: &[(&str, &str)] = &[
    ("甲", "コウ"),
    ("高", "コウ"),
    ("回", "カイ"),
    ("義", "ギ"),
    ("議", "ギ"),
    ("室", "シツ"),
    ("会議", "カイギ"),
    ("議室", "ギシツ"),
    ("高会", "コウエ"),
    ("。", "。"),
];

fn zenz_for_three_words() -> FakeZenz {
    let scores = [
        ("甲", -5.0),
        ("回義", -9.0),
        ("義室", -8.0),
        ("甲回義室。", -10.0),
        ("高回義室。", -6.0),
        ("甲会議室。", -5.0),
        ("甲回議室。", -6.0),
    ];
    let beams = [
        ("コウ", vec![("高".to_string(), -1.0)]),
        ("カイギ", vec![("会議".to_string(), -1.0)]),
        ("ギシツ", vec![("議室".to_string(), -2.0)]),
    ];
    FakeZenz {
        scores: scores.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        beams: beams.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        ..FakeZenz::default()
    }
}

#[test]
fn when_the_best_pair_changes_the_reading_the_overlapping_pair_is_still_tried() {
    let analyzer = FakeAnalyzer::new(THREE_WORDS);
    let mut zenz = zenz_for_three_words();
    let output = run_stage1(&mut zenz, &analyzer, "甲回義室。", &never_cancel()).expect("段階1");
    // 回義（余裕 5）と義室（余裕 4）はどちらも候補。回義は「高」と並ぶと読みが変わるので、義室を採る
    let pairs: Vec<(&str, Option<f64>)> = output
        .merged_candidates
        .iter()
        .map(|c| (c.original.as_str(), c.sentence_margin))
        .collect();
    assert_eq!(pairs, vec![("回義", Some(5.0)), ("義室", Some(4.0))]);
    assert_eq!(output.text, "高回議室。");
    let changes: Vec<(&str, &str)> = output
        .edits
        .iter()
        .map(|e| (e.before.as_str(), e.after.as_str()))
        .collect();
    assert_eq!(changes, vec![("甲", "高"), ("義室", "議室")]);
}
