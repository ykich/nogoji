//! 全文ローマ字の段階を、Python の参照実装の記録（tests/fixtures/romaji_full_golden.json）と比べる（その2）。
//!
//! 表の節、大文字の語がくっついた語、記号の名前・ファイル名の切れ目、コマンドの形、名前の表記、閾値の下限と余裕の丸め、
//! 偽のモデルで直す例（fix）と、記録から閾値ごとに作り直す例（materialize）。

mod golden_full;

use golden_full::{
    assert_json_close, cases, chars, extra_words, fix_case, flag, golden, index, number, spellings_named, table_of,
    text, with_extra,
};
use nogoji_model::romaji_full::command::typed_names_in_command_form;
use nogoji_model::romaji_full::materialize::materialize;
use nogoji_model::romaji_full::multi_caps::multi_caps_run;
use nogoji_model::romaji_full::name_split::{name_split, starts_with_symbol_name};
use nogoji_model::romaji_full::rules::{round_margin, run_threshold};
use nogoji_model::romaji_full::sections::bundled_sections;
use nogoji_model::romaji_full::segment::Piece;
use nogoji_model::romaji_full::spacing::respelled_name;
use nogoji_model::romaji_full::table::EnglishTable;
use serde_json::{json, Value};

fn pairs(table: &EnglishTable) -> Value {
    Value::Array(table.entries().map(|(k, v)| json!([k, v])).collect())
}

#[test]
fn sections_match_python() {
    let record = &golden()["sections"];
    let sections = bundled_sections();
    assert_eq!(json!(sections.tool_names), record["tools"]);
    assert_eq!(json!(sections.command_words), record["commands"]);
    assert_eq!(pairs(&sections.symbol_names), record["symbols"]);
    assert_eq!(pairs(&sections.multi_word_names), record["multi_words"]);
}

#[test]
fn multi_caps_runs_match_python() {
    for case in cases("multi_caps") {
        let token = chars(&case[0]);
        let spellings = spellings_named(text(&case[2]));
        let words = extra_words(&case[3]);
        let found = with_extra(&words, |english| {
            multi_caps_run(&token, &spellings, english, case[1].as_str(), case[5].as_str())
        })
        .expect("判定");
        assert_eq!(json!(found), case[4], "{case}");
    }
}

#[test]
fn name_splits_match_python() {
    for case in cases("name_split") {
        let token = chars(&case[0]);
        let spellings = spellings_named(text(&case[2]));
        let words = extra_words(&case[3]);
        let found = with_extra(&words, |english| {
            name_split(&token, &spellings, english, case[1].as_str(), case[6].as_str())
        })
        .expect("判定");
        let found = found.map(|split| json!([split.end, split.respelling, split.guessed]));
        assert_eq!(found.unwrap_or(Value::Null), case[4], "{case}");
        assert_eq!(Value::Bool(starts_with_symbol_name(&token)), case[5], "{case}");
    }
}

fn piece_of(value: &Value) -> Piece {
    Piece {
        start: index(&value[0]),
        end: index(&value[1]),
        output: text(&value[2]).to_string(),
        english: flag(&value[3]),
        mark: flag(&value[4]),
        name: flag(&value[5]),
        forced: false,
    }
}

fn pieces_json(pieces: &[Piece]) -> Value {
    Value::Array(
        pieces
            .iter()
            .map(|p| json!([p.start, p.end, p.output, p.english, p.mark, p.name]))
            .collect(),
    )
}

#[test]
fn command_form_matches_python() {
    let segment_table = EnglishTable::from_pairs([
        ("github", "GitHub"),
        ("issue", "issue"),
        ("api", "API"),
        ("note", "note"),
        ("slack", "Slack"),
    ]);
    for case in cases("command_form") {
        let run = chars(&case[0]);
        let table = if text(&case[1]) == "segment" {
            segment_table.clone()
        } else {
            table_of(&case[1])
        };
        let path: Vec<Piece> = case[2].as_array().expect("道").iter().map(piece_of).collect();
        let found = typed_names_in_command_form(&run, &table, &path);
        assert_eq!(pieces_json(&found), case[3], "{}", case[0]);
    }
}

#[test]
fn respelled_names_match_python() {
    for case in cases("respelled") {
        let found = respelled_name(
            &chars(&case[0]),
            index(&case[1]),
            text(&case[2]),
            index(&case[3]),
            text(&case[4]),
        );
        assert_eq!(found, text(&case[5]), "{case}");
    }
}

#[test]
fn run_thresholds_and_rounding_match_python() {
    for case in cases("run_threshold") {
        assert_eq!(
            run_threshold(number(&case[0]), flag(&case[1])),
            number(&case[2]),
            "{case}"
        );
    }
    for case in cases("rounding") {
        assert_eq!(round_margin(number(&case[0])), number(&case[1]), "{case}");
    }
}

#[test]
fn fix_with_fake_model_matches_python() {
    let all = cases("fix");
    for case in all {
        let threshold = number(&case["threshold"]);
        let output = fix_case(case, threshold);
        let context = format!("{:?} @ {threshold}", text(&case["source"]));
        assert_eq!(output.text, text(&case["output"]), "{context}");
        let mut records = serde_json::to_value(&output.records).expect("記録");
        for record in records.as_array_mut().expect("配列") {
            record.as_object_mut().expect("記録").remove("latency_ms");
        }
        assert_json_close(&records, &case["records"], &context);
    }
    eprintln!("fix の例: {} 件", all.len());
}

#[test]
fn materialize_matches_python() {
    let fixes = cases("fix");
    let mut current: Option<(usize, Vec<nogoji_model::romaji_full::RunRecord>)> = None;
    for case in cases("materialize") {
        let number_of_case = index(&case[0]);
        let fix = &fixes[number_of_case];
        if current.as_ref().map(|(n, _)| *n) != Some(number_of_case) {
            current = Some((number_of_case, fix_case(fix, number(&fix["threshold"])).records));
        }
        let records = current.as_ref().map(|(_, r)| r.as_slice()).unwrap_or_default();
        let threshold = number(&case[1]);
        let found = materialize(text(&fix["source"]), records, threshold).expect("作り直せる");
        assert_eq!(found, text(&case[2]), "{:?} @ {threshold}", text(&fix["source"]));
    }
}
