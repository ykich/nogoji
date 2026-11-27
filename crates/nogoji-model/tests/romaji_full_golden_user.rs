//! 利用者の語（ユーザー辞書）を、Python の参照実装の記録（tests/fixtures/romaji_full_golden.json の user_* の鍵）と比べる。
//!
//! 記録は tools/export_romaji_full_golden.py（tools/export_romaji_full_golden_user.py）が書き出す。例の文と語は手書きと
//! eval/tests の利用者の語の試験の文字列だけ。表は同梱の表に語を当てたもの（Python の `with_user_words`）。

mod golden_full;

use golden_full::{
    assert_close, assert_json_close, cases, chars, extra_words, fix_case, flag, index, number, text, user_tables,
    with_extra,
};
use nogoji_model::romaji_full::materialize::materialize;
use nogoji_model::romaji_full::phrase::looks_like_english_phrase_with;
use nogoji_model::romaji_full::rules::{is_english_word_with, is_known_english_with};
use nogoji_model::romaji_full::runs::find_run_spans_and_respellings_with;
use nogoji_model::romaji_full::segment::segment_forced;
use nogoji_model::romaji_full::spacing::absorbed_spaces_with;
use nogoji_model::romaji_full::table::bundled_table;
use nogoji_model::romaji_full::user_words::{
    parse_user_word_lines, parse_user_words_text, UserWords, MAX_RECORDED_SKIPS,
};
use serde_json::{json, Value};

/// 読んだ語を、記録の形（words・skipped）と比べる。飛ばした行の記録は `MAX_RECORDED_SKIPS` 件まで（数は全部）。
fn assert_parsed(words: &UserWords, theirs: &Value, context: &str) {
    let ours: Vec<Value> = words.entries().map(|(k, v)| json!([k, v])).collect();
    assert_eq!(Value::Array(ours), theirs["words"], "{context}");
    let skipped = theirs["skipped"].as_array().expect("飛ばした行");
    assert_eq!(words.skipped_count(), skipped.len(), "{context}");
    let ours: Vec<Value> = words
        .skipped()
        .iter()
        .map(|s| json!([s.line, s.reason.as_str()]))
        .collect();
    let expected = &skipped[..skipped.len().min(MAX_RECORDED_SKIPS)];
    assert_eq!(ours, expected, "{context}");
}

#[test]
fn parsing_matches_python() {
    for case in cases("user_words_parse") {
        let source = text(&case[0]);
        assert_parsed(&parse_user_words_text(source), &case[1], &format!("{source:?}"));
    }
    for case in cases("user_words_parse_lines") {
        let lines: Vec<&str> = case[0].as_array().expect("行").iter().map(text).collect();
        assert_parsed(
            &parse_user_word_lines(lines.iter().copied()),
            &case[1],
            &format!("{lines:?}"),
        );
    }
    eprintln!("読み込みの例: {} 件", cases("user_words_parse").len());
}

#[test]
fn run_spans_match_python() {
    for case in cases("user_runs") {
        let chars = chars(&case["text"]);
        let tables = user_tables(&case["words"], bundled_table());
        let words = extra_words(&case["english"]);
        let spellings = tables.spellings(bundled_table());
        let (spans, respellings) = with_extra(&words, |english| {
            find_run_spans_and_respellings_with(&chars, &spellings, english, tables.run_names())
        })
        .expect("並び");
        let context = format!("{} / {} / {}", case["text"], case["words"], case["english"]);
        let spans: Vec<Value> = spans.iter().map(|s| json!([s.start, s.end, s.kind.as_str()])).collect();
        assert_eq!(Value::Array(spans), case["runs"], "{context}");
        let respellings: Vec<Value> = respellings.iter().map(|(start, s)| json!([start, s])).collect();
        assert_eq!(Value::Array(respellings), case["respellings"], "{context}");
    }
}

#[test]
fn segmentations_match_python() {
    for case in cases("user_segment") {
        let run = chars(&case["run"]);
        let tables = user_tables(&case["words"], bundled_table());
        let words = extra_words(&case["extra"]);
        let fold_capital = flag(&case["fold_capital"]);
        let table = tables.segment_table(bundled_table());
        let found = with_extra(&words, |extra| {
            segment_forced(&run, table, extra, fold_capital, tables.forced())
        })
        .expect("分けられる");
        let expected = case["result"].as_array().expect("配列");
        let context = format!(
            "{} / {} / {} / {fold_capital}",
            case["run"], case["words"], case["extra"]
        );
        let readings: Vec<String> = found.iter().map(|s| s.reading()).collect();
        let theirs: Vec<&str> = expected.iter().map(|s| text(&s["reading"])).collect();
        assert_eq!(readings, theirs, "{context}");
        for (seg, theirs) in found.iter().zip(expected) {
            assert_close(seg.cost, &theirs["cost"], &context);
            assert_eq!(json!(seg.converted_table_words), theirs["table"], "{context}");
            let pieces: Vec<Value> = seg
                .pieces
                .iter()
                .map(|p| json!([p.start, p.end, p.output, p.english, p.mark, p.name]))
                .collect();
            assert_eq!(Value::Array(pieces), theirs["pieces"], "{context}");
            assert!(
                seg.pieces.iter().all(|p| !p.forced),
                "{context}: 固定の辺が開かれていない"
            );
        }
    }
}

#[test]
fn english_phrases_match_python() {
    for case in cases("user_phrase") {
        let tables = user_tables(&case[1], bundled_table());
        let words = extra_words(&case[2]);
        let found = with_extra(&words, |extra| {
            looks_like_english_phrase_with(
                text(&case[0]),
                tables.phrase_table(bundled_table()),
                extra,
                tables.phrase_names(),
            )
        })
        .expect("判定");
        assert_eq!(Value::Bool(found), case[3], "{} / {} / {}", case[0], case[1], case[2]);
    }
}

#[test]
fn absorbed_spaces_match_python() {
    for case in cases("user_absorb") {
        let tables = user_tables(&case[1], bundled_table());
        let (left, right) = absorbed_spaces_with(
            &chars(&case[0]),
            index(&case[2]),
            index(&case[3]),
            text(&case[4]),
            tables.symbol_names(),
        );
        assert_eq!(json!([left, right]), case[5], "{case}");
    }
}

#[test]
fn english_words_match_python() {
    for case in cases("user_english_word") {
        let tables = user_tables(&case[1], bundled_table());
        let words = extra_words(&case[2]);
        let word = text(&case[0]);
        let (english, known) = with_extra(&words, |extra| {
            let english = is_english_word_with(word, bundled_table(), tables.user_keys(), extra);
            let known = is_known_english_with(word, bundled_table(), tables.user_keys(), extra);
            (english.expect("判定"), known.expect("判定"))
        });
        assert_eq!(json!([english, known]), json!([case[3], case[4]]), "{case}");
    }
}

#[test]
fn fix_with_fake_model_matches_python() {
    let all = cases("user_fix");
    for case in all {
        let threshold = number(&case["threshold"]);
        let output = fix_case(case, threshold);
        let context = format!(
            "{:?} / {} @ {threshold}",
            text(&case["source"]),
            case["spec"]["user_words"]
        );
        assert_eq!(output.text, text(&case["output"]), "{context}");
        let mut records = serde_json::to_value(&output.records).expect("記録");
        for record in records.as_array_mut().expect("配列") {
            record.as_object_mut().expect("記録").remove("latency_ms");
        }
        assert_json_close(&records, &case["records"], &context);
        // 記録から作り直した出力も同じ（Python の romaji_full_eval.materialize と同じ置き換え）
        let rebuilt = materialize(text(&case["source"]), &output.records, threshold).expect("作り直せる");
        assert_eq!(rebuilt, output.text, "{context}");
    }
    eprintln!("利用者の語で直す例: {} 件", all.len());
}
