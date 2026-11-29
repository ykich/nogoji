//! 段階1 の最初の、1字ずつに割れた漢字を直す処理（`split_kanji`。Rust だけ）を、偽物のモデルと採点で確かめる。
//! 文はすべてこの試験のために作ったもの。

mod common;

use std::sync::atomic::AtomicBool;

use common::split::{Answer, GreedyZenz, TableScorer};
use common::FakeAnalyzer;
use nogoji_model::split_kanji::{
    run_split_kanji, span_readings, span_readings_limited, KanjiReadingIndex, ReadingKind, SplitKanjiOutput,
    SplitKanjiStats, MAX_CONSECUTIVE_SCORE_FAILURES, MAX_READING_SEARCH_STEPS, MAX_RUN_READING_SEARCH_STEPS,
    MAX_SPLIT_KANJI_SPANS, MIN_SPLIT_KANJI_GAIN,
};
use nogoji_model::zenz_text::INPUT_TAG;
use nogoji_model::ProofreadError;

/// 「樹」「宇」「文」は辞書にない字（1字ずつの未知語）。正しくは「十分」（じゅ|う|ぶん を区切って変換した跡）。
const WORDS: &[(&str, &str)] = &[
    ("時間", "ジカン"),
    ("は", "ハ"),
    ("ある", "アル"),
    ("。", "。"),
    ("十分", "ジュウブン"),
    ("行目", "ギョウメ"),
];
const LINE: &str = "時間は樹宇文ある。";
const FIXED_LINE: &str = "時間は十分ある。";

fn index() -> KanjiReadingIndex {
    KanjiReadingIndex::from_entries([("樹", "ジュ"), ("宇", "ウ"), ("文", "ブン"), ("十分", "ジュウブン")])
        .expect("索引")
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn run(zenz: &mut GreedyZenz, scorer: &mut TableScorer, text: &str) -> Result<SplitKanjiOutput, ProofreadError> {
    run_split_kanji(zenz, &FakeAnalyzer::new(WORDS), &index(), scorer, text, &never())
}

fn fixing_zenz() -> GreedyZenz {
    GreedyZenz::converting(&[("ジュウブン", "十分")])
}

#[test]
fn a_run_of_unrelated_single_kanji_is_replaced_by_the_word_its_readings_spell() {
    let mut zenz = fixing_zenz();
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-20.0))]);
    let output = run(&mut zenz, &mut scorer, LINE).expect("処理");
    assert_eq!(output.edits.len(), 1);
    let edit = &output.edits[0];
    assert_eq!(
        (edit.start, edit.end, edit.before.as_str(), edit.after.as_str()),
        (3, 6, "樹宇文", "十分")
    );
    assert_eq!(edit.margin, 20.0);
    // 元の行を先に採点し、候補は1つずつ元の行に当てて採点する
    assert_eq!(scorer.lines, vec![LINE.to_string(), FIXED_LINE.to_string()]);
    // 出すトークンの上限は 読みの字数 × 2 + 8（試作と同じ）
    assert_eq!(zenz.greedy_calls.borrow()[0].1, 5 * 2 + 8);
    let expected = SplitKanjiStats {
        spans: 1,
        reading_search_steps: 3,
        conversions: 1,
        candidates: 1,
        score_calls: 2,
        replaced: 1,
        ..SplitKanjiStats::default()
    };
    assert_eq!(output.stats, expected);
}

#[test]
fn the_prompt_is_the_reconversion_prompt_with_the_sentence_as_context() {
    let mut zenz = fixing_zenz();
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-30.0))]);
    run(&mut zenz, &mut scorer, LINE).expect("処理");
    let prompt = zenz.greedy_calls.borrow()[0].0.clone();
    assert_eq!(
        prompt,
        format!("\u{ee02}時間は\u{ee07}ある。{INPUT_TAG}ジュウブン\u{ee01}")
    );
}

#[test]
fn a_gain_of_exactly_the_threshold_replaces_and_just_below_does_not() {
    assert_eq!(MIN_SPLIT_KANJI_GAIN, 16.0);
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-36.0)), (FIXED_LINE, Answer::Score(-20.0))]);
    let output = run(&mut fixing_zenz(), &mut scorer, LINE).expect("処理");
    assert_eq!(output.edits.len(), 1, "ちょうど 16 は置き換える");
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-35.5)), (FIXED_LINE, Answer::Score(-20.0))]);
    let output = run(&mut fixing_zenz(), &mut scorer, LINE).expect("処理");
    assert!(output.edits.is_empty(), "15.5 は置き換えない");
    assert_eq!((output.stats.candidates, output.stats.replaced), (1, 0));
}

/// 「東西」「南」「北」に割れる正しい並び。読みは「東西南北」（語1つ）と「当世」＋「南北」（語2つ）。
/// 偽の解析器は最長一致なので、「南北」を語にすると「東西」「南北」に割れてしまう。候補の「当世南北」は1語にしておく
const COMPASS_WORDS: &[(&str, &str)] = &[
    ("東西", "トウザイ"),
    ("南", "ミナミ"),
    ("北", "キタ"),
    ("当世南北", "トウセイナンボク"),
    ("に", "ニ"),
    ("歩く", "アルク"),
    ("。", "。"),
];

fn compass_index() -> KanjiReadingIndex {
    KanjiReadingIndex::from_entries([
        ("東", "トウ"),
        ("西", "ザイ"),
        ("西", "セイ"),
        ("南", "ナン"),
        ("北", "ボク"),
        ("東西南北", "トウザイナンボク"),
        ("当世", "トウセイ"),
        ("南北", "ナンボク"),
    ])
    .expect("索引")
}

#[test]
fn a_legitimate_run_is_checked_but_kept_when_the_gain_is_low() {
    let text = "東西南北に歩く。";
    let mut zenz = GreedyZenz::converting(&[("トウザイナンボク", "東西南北"), ("トウセイナンボク", "当世南北")]);
    let mut scorer = TableScorer::new(&[(text, Answer::Score(-20.0)), ("当世南北に歩く。", Answer::Score(-35.0))]);
    let analyzer = FakeAnalyzer::new(COMPASS_WORDS);
    let output = run_split_kanji(&mut zenz, &analyzer, &compass_index(), &mut scorer, text, &never()).expect("処理");
    assert!(output.edits.is_empty());
    // 語1つの読みが先。元の並びと同じ出力（東西南北）は候補にしない
    assert_eq!(zenz.greedy_readings(), vec!["トウザイナンボク", "トウセイナンボク"]);
    assert_eq!(
        (output.stats.spans, output.stats.conversions, output.stats.candidates),
        (1, 2, 1)
    );
}

#[test]
fn readings_are_ordered_by_kind_then_commonness_then_reading() {
    let found = span_readings(&compass_index(), "東西南北", &never()).expect("読み");
    let order: Vec<(&str, ReadingKind)> = found.readings.iter().map(|r| (r.reading.as_str(), r.kind)).collect();
    assert_eq!(
        order,
        vec![
            ("とうざいなんぼく", ReadingKind::OneWord),
            ("とうせいなんぼく", ReadingKind::TwoWords)
        ]
    );
    // 重みは字ごとの ln(1 + 語の数) の和（ここでは どの読みも1語なので 4 × ln 2）
    assert!((found.readings[0].weight - 4.0 * 2f64.ln()).abs() < 1e-12);
    // 語の数が多い読みが先（同じ種類のとき）
    let index = KanjiReadingIndex::from_entries([
        ("甲", "コウ"),
        ("甲", "カブト"),
        ("甲", "カブト"),
        ("乙", "オツ"),
        ("甲乙", "コウオツ"),
        ("兜乙", "カブトオツ"),
    ])
    .expect("索引");
    let readings: Vec<String> = span_readings(&index, "甲乙", &never())
        .expect("読み")
        .readings
        .into_iter()
        .map(|r| r.reading)
        .collect();
    assert_eq!(readings, vec!["かぶとおつ", "こうおつ"]);
}

#[test]
fn a_candidate_that_is_more_than_two_words_or_has_an_unknown_word_is_not_scored() {
    // 「樹宇」は辞書にない語を含む。「ある」は漢字だけでない。「樹宇文」は元の並びと同じ
    for (output, scored) in [("十分", true), ("樹宇", false), ("ある", false), ("樹宇文", false)] {
        let mut zenz = GreedyZenz::converting(&[("ジュウブン", output)]);
        let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-20.0))]);
        let result = run(&mut zenz, &mut scorer, LINE).expect("処理");
        assert_eq!(result.stats.candidates, usize::from(scored), "{output}");
    }
    // 「十」「分」「千」は1字ずつの辞書の語。2語まではよく、3語は取らない
    let words = FakeAnalyzer::new(&[
        ("時間", "ジカン"),
        ("は", "ハ"),
        ("ある", "アル"),
        ("十", "ジュウ"),
        ("分", "ブン"),
        ("千", "セン"),
    ]);
    for (output, scored) in [("十分", true), ("十分千", false)] {
        let mut zenz = GreedyZenz::converting(&[("ジュウブン", output)]);
        let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-30.0))]);
        let result = run_split_kanji(&mut zenz, &words, &index(), &mut scorer, LINE, &never()).expect("処理");
        assert_eq!(result.stats.candidates, usize::from(scored), "{output}");
    }
}

#[test]
fn positions_count_characters_across_a_crlf_and_a_multi_byte_character_before_the_span() {
    let text = "😀行目\r\n時間は樹宇文ある。";
    let mut zenz = fixing_zenz();
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-20.0))]);
    let output = run(&mut zenz, &mut scorer, text).expect("処理");
    let edit = &output.edits[0];
    assert_eq!((edit.start, edit.end, edit.before.as_str()), (8, 11, "樹宇文"));
    // 採点するのは、並びのある行だけ（改行は含めない）
    assert_eq!(scorer.lines, vec![LINE.to_string(), FIXED_LINE.to_string()]);
}

#[test]
fn several_runs_on_one_line_are_each_judged_against_the_original_line() {
    let text = "樹宇文と樹宇文。";
    let mut scorer = TableScorer::new(&[
        (text, Answer::Score(-60.0)),
        ("十分と樹宇文。", Answer::Score(-40.0)),
        ("樹宇文と十分。", Answer::Score(-41.0)),
    ]);
    let output = run(&mut fixing_zenz(), &mut scorer, text).expect("処理");
    let spans: Vec<(usize, usize)> = output.edits.iter().map(|e| (e.start, e.end)).collect();
    assert_eq!(spans, vec![(0, 3), (4, 7)]);
    assert_eq!(output.stats.score_calls, 3, "元の行は1回だけ採点する");
}

#[test]
fn a_line_that_cannot_be_scored_is_skipped_before_any_conversion() {
    for (answer, unscorable, failed) in [(Answer::TooLong, 1, 0), (Answer::Fails, 0, 1)] {
        let mut zenz = fixing_zenz();
        let mut scorer = TableScorer::new(&[(LINE, answer)]);
        let output = run(&mut zenz, &mut scorer, LINE).expect("処理");
        assert!(output.edits.is_empty());
        assert!(zenz.greedy_calls.borrow().is_empty(), "変換しない");
        let stats = output.stats;
        assert_eq!(
            (stats.unscorable_lines, stats.failed_scores, stats.unjudged_spans),
            (unscorable, failed, 1)
        );
    }
}

#[test]
fn failures_on_candidate_lines_and_conversions_are_counted_by_kind() {
    for (answer, unscorable, failed) in [(Answer::TooLong, 1, 0), (Answer::Fails, 0, 1)] {
        let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, answer)]);
        let output = run(&mut fixing_zenz(), &mut scorer, LINE).expect("処理");
        assert!(output.edits.is_empty());
        let stats = output.stats;
        assert_eq!(
            (stats.candidates, stats.unscorable_candidates, stats.failed_scores),
            (1, unscorable, failed)
        );
    }
    let mut zenz = fixing_zenz();
    zenz.overflow.push("ジュウブン".to_string());
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0))]);
    let output = run(&mut zenz, &mut scorer, LINE).expect("処理");
    let stats = output.stats;
    assert_eq!(
        (stats.conversions, stats.conversion_overflows, stats.candidates),
        (1, 1, 0)
    );
}

#[test]
fn runs_without_readings_are_not_scored_and_runs_over_the_cap_are_counted() {
    // 「甲」「乙」は索引に読みがない（1字ずつの未知語なので確かめる並びにはなる）
    let text = "甲乙、".repeat(MAX_SPLIT_KANJI_SPANS + 1);
    let mut scorer = TableScorer::new(&[]);
    let output = run(&mut fixing_zenz(), &mut scorer, &text).expect("処理");
    let stats = output.stats;
    assert_eq!((stats.spans, stats.skipped_spans), (MAX_SPLIT_KANJI_SPANS, 1));
    assert_eq!(
        (stats.spans_without_readings, stats.score_calls),
        (MAX_SPLIT_KANJI_SPANS, 0)
    );
}

#[test]
fn a_run_inside_code_or_too_short_or_too_long_is_not_checked() {
    let mut scorer = TableScorer::new(&[]);
    for text in ["`樹宇文`", "樹は", "樹宇文樹宇文樹宇文。"] {
        let output = run(&mut fixing_zenz(), &mut scorer, text).expect("処理");
        assert_eq!(output.stats.spans, 0, "{text}");
    }
}

static CANCEL_AFTER_GREEDY: AtomicBool = AtomicBool::new(false);

#[test]
fn cancelling_stops_the_pass_between_conversions_and_scoring() {
    let mut zenz = fixing_zenz();
    zenz.cancel_after_greedy = Some(&CANCEL_AFTER_GREEDY);
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Score(-20.0))]);
    let text = format!("{LINE}\n{LINE}");
    let result = run_split_kanji(
        &mut zenz,
        &FakeAnalyzer::new(WORDS),
        &index(),
        &mut scorer,
        &text,
        &CANCEL_AFTER_GREEDY,
    );
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    assert_eq!(zenz.greedy_calls.borrow().len(), 1);
    assert_eq!(scorer.lines.len(), 1, "候補の行は採点しない");
    // 始める前に立っていたら、採点も変換もしない
    let cancelled = AtomicBool::new(true);
    let mut zenz = fixing_zenz();
    let mut scorer = TableScorer::new(&[]);
    let result = run_split_kanji(
        &mut zenz,
        &FakeAnalyzer::new(WORDS),
        &index(),
        &mut scorer,
        LINE,
        &cancelled,
    );
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    assert!(scorer.lines.is_empty() && zenz.greedy_calls.borrow().is_empty());
}

/// 片仮名3字の読みを `count` 個（ァ〜ヶの組み合わせ。重ならない）。
fn katakana_readings(count: usize) -> Vec<String> {
    let letters: Vec<char> = ('ァ'..='ヶ').collect();
    (0..count)
        .map(|n| {
            let size = letters.len();
            [n / (size * size) % size, n / size % size, n % size]
                .iter()
                .map(|&i| letters[i])
                .collect()
        })
        .collect()
}

/// 「甲」「乙」の読みが 500 個ずつあり、「甲」の読みはどれも語の読みの頭（どの選び方も先へ進む）索引。
/// 「甲乙」の読みを探すと、試す選び方は 500 + 500 × 500 で、並び1つの上限 200,000 を超える
fn wide_index() -> KanjiReadingIndex {
    let readings = katakana_readings(500);
    let words: Vec<String> = readings.iter().map(|r| format!("{r}ン")).collect();
    let mut entries: Vec<(&str, &str)> = readings.iter().map(|r| ("甲", r.as_str())).collect();
    entries.extend(readings.iter().map(|r| ("乙", r.as_str())));
    entries.extend(words.iter().map(|w| ("甲甲", w.as_str())));
    KanjiReadingIndex::from_entries(entries).expect("索引")
}

#[test]
fn a_reading_search_that_reaches_the_step_cap_stops_and_is_counted() {
    let mut scorer = TableScorer::new(&[]);
    let analyzer = FakeAnalyzer::new(WORDS);
    let output = run_split_kanji(
        &mut fixing_zenz(),
        &analyzer,
        &wide_index(),
        &mut scorer,
        "甲乙。",
        &never(),
    )
    .expect("処理");
    let stats = output.stats;
    assert_eq!(
        (stats.spans, stats.reading_search_capped, stats.spans_without_readings),
        (1, 1, 1)
    );
    assert_eq!(
        (stats.reading_search_steps, stats.reading_budget_exhausted),
        (MAX_READING_SEARCH_STEPS, 0)
    );
    assert_eq!(stats.score_calls, 0);
    // 上限を小さくすると、小さな索引でも止まる
    let found = span_readings_limited(&compass_index(), "東西南北", 3, &never()).expect("読み");
    assert!(found.search_capped && found.readings.is_empty());
    assert_eq!(found.steps, 3);
    let found = span_readings_limited(&compass_index(), "東西南北", 1_000, &never()).expect("読み");
    assert!(!found.search_capped && found.readings.len() == 2);
}

#[test]
fn the_reading_search_of_one_run_has_a_total_step_cap() {
    // 並び1つで 200,000 ずつ使うので、5 つで 1 回の校閲の上限 1,000,000 を使い切る。6 つ目は探さない
    assert_eq!(MAX_RUN_READING_SEARCH_STEPS, 5 * MAX_READING_SEARCH_STEPS);
    let text = "甲乙、".repeat(6);
    let mut scorer = TableScorer::new(&[]);
    let analyzer = FakeAnalyzer::new(WORDS);
    let output = run_split_kanji(
        &mut fixing_zenz(),
        &analyzer,
        &wide_index(),
        &mut scorer,
        &text,
        &never(),
    )
    .expect("処理");
    let stats = output.stats;
    assert_eq!(
        (stats.spans, stats.reading_search_capped, stats.reading_budget_exhausted),
        (6, 5, 1)
    );
    assert_eq!(stats.reading_search_steps, MAX_RUN_READING_SEARCH_STEPS);
    assert_eq!(
        stats.spans_without_readings, 5,
        "探さなかった並びは、読みがなかった並びに数えない"
    );
}

#[test]
fn a_cancel_during_the_reading_search_stops_it() {
    let cancelled = AtomicBool::new(true);
    let result = span_readings(&compass_index(), "東西南北", &cancelled);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

#[test]
fn a_run_of_exactly_eight_kanji_is_checked() {
    let mut scorer = TableScorer::new(&[]);
    let output = run(&mut fixing_zenz(), &mut scorer, "樹宇文樹宇文樹宇。").expect("処理");
    assert_eq!(output.stats.spans, 1);
}

#[test]
fn scoring_stops_for_the_rest_of_the_run_after_two_unexpected_failures_in_a_row() {
    assert_eq!(MAX_CONSECUTIVE_SCORE_FAILURES, 2);
    // 1行目は候補の行の採点が失敗、2行目は元の行の採点が失敗（2回続いた）。3行目は採点しない（決めていない行なので、
    // 採点したら試験が落ちる）
    let text = format!("{LINE}\nいまは樹宇文ある。\nきのうは樹宇文ある。");
    let mut scorer = TableScorer::new(&[
        (LINE, Answer::Score(-40.0)),
        (FIXED_LINE, Answer::Fails),
        ("いまは樹宇文ある。", Answer::Fails),
    ]);
    let output = run(&mut fixing_zenz(), &mut scorer, &text).expect("処理");
    assert!(output.edits.is_empty());
    let stats = output.stats;
    assert_eq!(
        (stats.failed_scores, stats.scoring_stopped, stats.score_calls),
        (2, 1, 3)
    );
    assert_eq!((stats.unjudged_spans, stats.candidates), (2, 1));
    // 成功をはさむと、続いた数は数え直す
    let text = format!("{LINE}\n{LINE}");
    let mut scorer = TableScorer::new(&[(LINE, Answer::Score(-40.0)), (FIXED_LINE, Answer::Fails)]);
    let output = run(&mut fixing_zenz(), &mut scorer, &text).expect("処理");
    assert_eq!((output.stats.failed_scores, output.stats.scoring_stopped), (2, 0));
}

#[test]
fn when_scoring_stops_on_the_first_run_of_a_line_the_other_runs_are_not_converted() {
    // 「樹宇文」の読みは2つ（じゅうぶん → 十分、きうぶん → 機雨文）。1つ目の並びで、2つの候補の行の採点が続けて失敗する
    let index = KanjiReadingIndex::from_entries([
        ("樹", "ジュ"),
        ("樹", "キ"),
        ("宇", "ウ"),
        ("文", "ブン"),
        ("十分", "ジュウブン"),
        ("機雨文", "キウブン"),
    ])
    .expect("索引");
    let words: Vec<(&str, &str)> = [WORDS, &[("と", "ト"), ("機雨文", "キウブン")]].concat();
    let text = "樹宇文と樹宇文。";
    let mut zenz = GreedyZenz::converting(&[("ジュウブン", "十分"), ("キウブン", "機雨文")]);
    let mut scorer = TableScorer::new(&[
        (text, Answer::Score(-60.0)),
        ("十分と樹宇文。", Answer::Fails),
        ("機雨文と樹宇文。", Answer::Fails),
    ]);
    let output = run_split_kanji(
        &mut zenz,
        &FakeAnalyzer::new(&words),
        &index,
        &mut scorer,
        text,
        &never(),
    )
    .expect("処理");
    assert!(output.edits.is_empty());
    let stats = output.stats;
    assert_eq!(
        (stats.scoring_stopped, stats.failed_scores, stats.unjudged_spans),
        (1, 2, 1)
    );
    // 2つ目の並びは変換しない（貪欲法は1つ目の並びの2回だけ）
    assert_eq!(zenz.greedy_calls.borrow().len(), 2);
    assert_eq!(scorer.lines.len(), 3);
}
