//! 1字ずつに割れた漢字を直す処理（`split_kanji`。Rust だけ）を、アプリの経路（`Pipeline::proofread`）で確かめる。
//! 段階1 の最初に通し、ほかの段階1 の確認はその置き換えを動かさない。採点か読みの索引がなければ通さない。
//! 文はすべてこの試験のために作ったもの。

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use common::split::{Answer, GreedyZenz, ScoringGenerator, TableScorer};
use common::{FakeAnalyzer, FakeZenz};
use nogoji_model::kana_style::KanaStyleSettings;
use nogoji_model::pipeline::Pipeline;
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::split_kanji::KanjiReadingIndex;
use nogoji_model::Stage1Settings;

/// 「樹」「宇」「文」は1字ずつの辞書の語（隣り合う3語をまとめる確認の対象にもなる）。「汽車」は「記者」の取り違え。
const WORDS: &[(&str, &str)] = &[
    ("時間", "ジカン"),
    ("は", "ハ"),
    ("樹", "ジュ"),
    ("宇", "ウ"),
    ("文", "ブン"),
    ("十分", "ジュウブン"),
    ("充分", "ジュウブン"),
    ("ある", "アル"),
    ("。", "。"),
    ("汽車", "キシャ"),
    ("記者", "キシャ"),
    ("が", "ガ"),
    ("来た", "キタ"),
];
const TEXT: &str = "時間は樹宇文ある。汽車が来た。";
const SPLIT_FIXED: &str = "時間は充分ある。汽車が来た。";

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

/// 語ごとの確認は「汽車」を「記者」に（余裕 4.5）、3語をまとめる確認は「樹宇文」を「十分」に（余裕 7.8）直す zenz。
/// 1字ずつに割れた漢字を直す処理の貪欲法は「ジュウブン」を「充分」にする（どの処理が直したかを見分けるため）。
fn zenz() -> GreedyZenz {
    let scores: HashMap<String, f64> = [
        ("汽車", -5.0),
        ("汽車が来た。", -10.0),
        ("記者が来た。", -5.0),
        ("樹宇文", -8.0),
        ("時間は樹宇文ある。", -10.0),
        ("時間は十分ある。", -2.0),
    ]
    .into_iter()
    .map(|(text, score)| (text.to_string(), score))
    .collect();
    let beams: HashMap<String, Vec<(String, f64)>> = [
        ("キシャ", vec![("記者".to_string(), -0.5)]),
        ("ジュウブン", vec![("十分".to_string(), -0.2)]),
    ]
    .into_iter()
    .map(|(reading, outputs)| (reading.to_string(), outputs))
    .collect();
    GreedyZenz {
        inner: FakeZenz {
            scores,
            beams,
            ..FakeZenz::default()
        },
        ..GreedyZenz::converting(&[("ジュウブン", "充分")])
    }
}

fn index() -> KanjiReadingIndex {
    KanjiReadingIndex::from_entries([("樹", "ジュ"), ("宇", "ウ"), ("文", "ブン"), ("充分", "ジュウブン")])
        .expect("索引")
}

fn pipeline(
    scorer: Option<TableScorer>,
    index: Option<KanjiReadingIndex>,
) -> Pipeline<GreedyZenz, FakeAnalyzer, ScoringGenerator> {
    let generator = ScoringGenerator::new(scorer);
    let mut pipeline = Pipeline::new(
        zenz(),
        FakeAnalyzer::new(WORDS),
        Some(generator),
        Stage1Settings::default(),
    );
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    pipeline.set_kana_style_settings(KanaStyleSettings { enabled: false });
    if let Some(index) = index {
        pipeline.set_split_kanji_index(index);
    }
    pipeline
}

fn scorer() -> TableScorer {
    TableScorer::new(&[(TEXT, Answer::Score(-50.0)), (SPLIT_FIXED, Answer::Score(-30.0))])
}

#[test]
fn the_split_fix_comes_first_and_the_other_stage1_checks_leave_it_alone() {
    let mut pipeline = pipeline(Some(scorer()), Some(index()));
    let result = pipeline.proofread(TEXT, &never()).expect("校閲");
    // 3語をまとめる確認なら「十分」にするが、先に決めた「充分」を動かさない。離れた「汽車」は語ごとの確認が直す
    assert_eq!(result.stage1.text, "時間は充分ある。記者が来た。");
    let edits: Vec<(usize, usize, &str, &str)> = result
        .stage1
        .edits
        .iter()
        .map(|e| (e.start, e.end, e.before.as_str(), e.after.as_str()))
        .collect();
    assert_eq!(edits, vec![(3, 6, "樹宇文", "充分"), (9, 11, "汽車", "記者")]);
    assert_eq!(result.split_kanji.edits.len(), 1);
    assert_eq!(result.split_kanji.stats.replaced, 1);
    assert_eq!(result.split_kanji.stats.unavailable, 0);
    // 先に決めた置き換えに重なる語・並びは、どの確認でも確かめない
    assert!(result.stage1.candidates.iter().all(|c| c.end <= 3 || 6 <= c.start));
    assert!(result
        .stage1
        .merged_candidates
        .iter()
        .all(|c| c.end <= 3 || 6 <= c.start));
    assert!(result.timings.split_kanji_ms.is_some());
    assert_eq!(result.final_text, "時間は充分ある。記者が来た。");
}

#[test]
fn without_the_stage2_scorer_the_pass_is_skipped_and_counted_as_unavailable() {
    let mut pipeline = pipeline(None, Some(index()));
    let result = pipeline.proofread(TEXT, &never()).expect("校閲");
    assert_eq!(result.split_kanji.stats.unavailable, 1);
    assert!(result.split_kanji.edits.is_empty());
    assert!(result.timings.split_kanji_ms.is_none());
    // ほかの段階1 の確認は今までどおり（3語をまとめる確認が「十分」にする）
    assert_eq!(result.stage1.text, "時間は十分ある。記者が来た。");
}

#[test]
fn without_the_reading_index_the_pass_is_skipped_and_nothing_is_scored() {
    let mut pipeline = pipeline(Some(TableScorer::new(&[])), None);
    assert!(!pipeline.has_split_kanji_index());
    let result = pipeline.proofread(TEXT, &never()).expect("校閲");
    assert_eq!(result.split_kanji.stats.unavailable, 1);
    assert_eq!(result.stage1.text, "時間は十分ある。記者が来た。");
}

#[test]
fn the_pass_is_skipped_without_stage2() {
    let mut pipeline: Pipeline<GreedyZenz, FakeAnalyzer, ScoringGenerator> =
        Pipeline::new(zenz(), FakeAnalyzer::new(WORDS), None, Stage1Settings::default());
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    pipeline.set_split_kanji_index(index());
    let result = pipeline.proofread(TEXT, &never()).expect("校閲");
    assert_eq!(result.split_kanji.stats.unavailable, 1);
    assert!(result.timings.split_kanji_ms.is_none());
}

/// 「樹宇文」のすぐ後に、平仮名から片仮名に切り替わったまま残った「せつメイ」がある文。
const MIXED_TEXT: &str = "樹宇文せつメイする。";

/// 混ざった並びの確認が「せつメイ」を「説明」にする zenz（語単位の余裕 11.9、文単位の余裕 10）。
fn zenz_with_mixed_kana() -> GreedyZenz {
    let scores: HashMap<String, f64> = [
        ("つメイ", -12.0),
        ("せつメイ", -12.0),
        (MIXED_TEXT, -30.0),
        ("樹宇文説明する。", -20.0),
    ]
    .into_iter()
    .map(|(text, score)| (text.to_string(), score))
    .collect();
    let beams: HashMap<String, Vec<(String, f64)>> =
        [("セツメイ".to_string(), vec![("説明".to_string(), -0.1)])].into();
    GreedyZenz {
        inner: FakeZenz {
            scores,
            beams,
            ..FakeZenz::default()
        },
        ..GreedyZenz::converting(&[("ジュウブン", "充分")])
    }
}

#[test]
fn the_mixed_kana_check_fixes_its_own_run_next_to_a_split_kanji_fix_without_touching_it() {
    let words: Vec<(&str, &str)> = [
        WORDS,
        &[
            ("せつ", "セツ"),
            ("メイ", "メイ"),
            ("する", "スル"),
            ("説明", "セツメイ"),
        ],
    ]
    .concat();
    let scorer = TableScorer::new(&[
        (MIXED_TEXT, Answer::Score(-50.0)),
        ("充分せつメイする。", Answer::Score(-30.0)),
    ]);
    let generator = ScoringGenerator::new(Some(scorer));
    let mut pipeline = Pipeline::new(
        zenz_with_mixed_kana(),
        FakeAnalyzer::new(&words),
        Some(generator),
        Stage1Settings::default(),
    );
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    pipeline.set_kana_style_settings(KanaStyleSettings { enabled: false });
    pipeline.set_split_kanji_index(index());
    let result = pipeline.proofread(MIXED_TEXT, &never()).expect("校閲");
    assert_eq!(result.stage1.text, "充分説明する。");
    let edits: Vec<(usize, usize, &str)> = result
        .stage1
        .edits
        .iter()
        .map(|e| (e.start, e.end, e.after.as_str()))
        .collect();
    assert_eq!(edits, vec![(0, 3, "充分"), (3, 7, "説明")]);
    // 混ざった並びの確認は、置き換えた「樹宇文」に重なる並びを確かめない（平仮名と片仮名の並びなので、もともと重ならない）
    assert!(result.stage1.mixed_kana_candidates.iter().all(|c| c.start >= 3));
}
