//! romaji 段階の、モデルを使わない部分を、Python の参照実装の記録（tests/fixtures/romaji_golden.json）と比べる。
//!
//! 記録は tools/export_romaji_golden.py が書き出す（例の文は手書き。乱数の例は種を固定）。
//! 並びまで比べる（同点の選び方が Python の dict の順で決まるため）。

use std::collections::HashMap;

use nogoji_core::Span;
use nogoji_model::romaji::kana::{ime_convert, ime_table, key_table, to_keys};
use nogoji_model::romaji::keyboard::adjacent_keys;
use nogoji_model::romaji::scripts::latin_scripts;
use nogoji_model::romaji::select::select_for_scoring;
use nogoji_model::romaji::spans::{find_latin_spans, is_romaji_word, split_latin_run, to_ascii_letters};
use nogoji_model::romaji::window::{
    edit_variants, gather_candidates, layouts_for, neighbour_options, protected_kana, Layout, Neighbour,
    DEFAULT_MAX_DISTANCE,
};
use serde_json::{json, Value};

const GOLDEN: &str = include_str!("fixtures/romaji_golden.json");

fn golden() -> Value {
    serde_json::from_str(GOLDEN).expect("記録の JSON")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("文字列")
}

#[test]
fn tables_match_python() {
    let golden = golden();
    let ime: HashMap<String, String> = serde_json::from_value(golden["ime_table"].clone()).expect("表");
    assert_eq!(&ime, ime_table());
    let keys: HashMap<String, String> = serde_json::from_value(golden["key_table"].clone()).expect("表");
    assert_eq!(&keys, key_table());
    let adjacent: HashMap<String, String> = serde_json::from_value(golden["adjacent_keys"].clone()).expect("表");
    let ours: HashMap<String, String> = adjacent_keys()
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    assert_eq!(adjacent, ours);
}

#[test]
fn kana_conversions_match_python() {
    let golden = golden();
    for case in golden["ime_convert"].as_array().expect("配列") {
        assert_eq!(ime_convert(text(&case[0])), text(&case[1]), "{}", case[0]);
    }
    for case in golden["to_keys"].as_array().expect("配列") {
        assert_eq!(to_keys(text(&case[0])).as_deref(), case[1].as_str(), "{}", case[0]);
    }
}

#[test]
fn spans_splits_and_romaji_words_match_python() {
    let golden = golden();
    for case in golden["latin_spans"].as_array().expect("配列") {
        let spans: Vec<Value> = find_latin_spans(text(&case[0]))
            .iter()
            .map(|s| json!([s.start, s.end]))
            .collect();
        assert_eq!(Value::Array(spans), case[1], "{}", case[0]);
    }
    for case in golden["split_latin_run"].as_array().expect("配列") {
        let splits: Vec<Value> = split_latin_run(&to_ascii_letters(text(&case[0])))
            .into_iter()
            .map(|(a, b, c)| json!([a, b, c]))
            .collect();
        assert_eq!(Value::Array(splits), case[1], "{}", case[0]);
    }
    for case in golden["romaji_word"].as_array().expect("配列") {
        assert_eq!(Value::Bool(is_romaji_word(text(&case[0]))), case[1], "{}", case[0]);
    }
}

#[test]
fn edit_variants_match_python_in_order() {
    for case in golden()["edits"].as_array().expect("配列") {
        let lo = case["lo"].as_u64().expect("lo") as usize;
        let hi = case["hi"].as_u64().expect("hi") as usize;
        let variants: Vec<Value> = edit_variants(text(&case["keys"]), lo, hi)
            .into_iter()
            .map(|(new, cost, delta, head, tail)| json!([new, cost, delta, head, tail]))
            .collect();
        assert_eq!(Value::Array(variants), case["variants"], "{}", case["keys"]);
    }
}

fn neighbour(value: &Value) -> Option<Neighbour> {
    if value.is_null() {
        return None;
    }
    Some(Neighbour {
        start: value["start"].as_u64().expect("start") as usize,
        end: value["end"].as_u64().expect("end") as usize,
        surface: text(&value["surface"]).to_string(),
        readings: value["readings"]
            .as_array()
            .expect("readings")
            .iter()
            .map(|r| text(r).to_string())
            .collect(),
        converted: value["converted"].as_bool().expect("converted"),
    })
}

fn option_records(n: Option<&Neighbour>) -> Value {
    Value::Array(
        neighbour_options(n)
            .into_iter()
            .map(|o| json!([o.keys, o.cost, o.kana, o.reverted, o.katakana]))
            .collect(),
    )
}

/// Python の記録と、わざと結果を変えた窓（Rust だけの規則）。(文, Rust の候補で置き換えた文。候補の順)
///
/// - 「ここkあり。」: 子音だけ先に確定して母音が抜けた形（kういう 型）の読み方（`romaji::vowel_rest`）。
///   Python は右隣の「あ」を窓に入れる読み方しか作らず、k + a が「か」になって成り立たないので候補 0。
///   Rust は右隣を窓に入れず、k の直後に母音を1つ足す（費用 2）。k だけの読み方は英字が残るので候補にならない
const RUST_ONLY_WINDOWS: [(&str, &[&str]); 1] = [(
    "ここkあり。",
    &[
        "ここかあり。",
        "ここきあり。",
        "ここくあり。",
        "ここけあり。",
        "こここあり。",
    ],
)];

/// わざと変えた窓なら、Python の記録が候補 0 のままか（記録が変わったら見直す）と、Rust の候補を確かめて true。
fn check_rust_only_window(case: &Value, chars: &[char], layouts: &[Layout]) -> bool {
    let Some((_, expected)) = RUST_ONLY_WINDOWS.iter().find(|(t, _)| *t == text(&case["text"])) else {
        return false;
    };
    assert_eq!(case["layouts"], json!([]), "{}: Python の記録が変わった", case["text"]);
    assert_eq!(
        case["candidates"],
        json!([]),
        "{}: Python の記録が変わった",
        case["text"]
    );
    let replaced: Vec<String> = gather_candidates(chars, layouts, DEFAULT_MAX_DISTANCE)
        .iter()
        .map(|c| c.replaced(chars))
        .collect();
    assert_eq!(replaced, *expected, "{}", case["text"]);
    true
}

#[test]
fn windows_layouts_and_candidates_match_python_in_order() {
    for case in golden()["windows"].as_array().expect("配列") {
        let chars: Vec<char> = text(&case["text"]).chars().collect();
        let span = Span::new(
            case["span"][0].as_u64().expect("span") as usize,
            case["span"][1].as_u64().expect("span") as usize,
        );
        let (left, right) = (neighbour(&case["left"]), neighbour(&case["right"]));
        assert_eq!(
            json!([option_records(left.as_ref()), option_records(right.as_ref())]),
            case["neighbour_options"]
        );
        let layouts = layouts_for(&chars, span, left.as_ref(), right.as_ref());
        if check_rust_only_window(case, &chars, &layouts) {
            continue;
        }
        let layout_records: Vec<Value> = layouts
            .iter()
            .map(|l| {
                json!({"start": l.start, "end": l.end, "pre": l.pre, "core": l.core, "post": l.post,
                    "pre_focus": [l.pre_focus.0, l.pre_focus.1], "post_focus": [l.post_focus.0, l.post_focus.1],
                    "cost": l.cost, "reverted": l.reverted, "left_kana": l.left_kana, "left_keys": l.left_keys,
                    "right_kana": l.right_kana, "right_keys": l.right_keys,
                    "scripts": l.scripts.iter().map(|s| s.as_str()).collect::<Vec<_>>()})
            })
            .collect();
        assert_eq!(Value::Array(layout_records), case["layouts"], "{}", case["text"]);
        let candidates = gather_candidates(&chars, &layouts, DEFAULT_MAX_DISTANCE);
        let records: Vec<Value> = candidates
            .iter()
            .map(|c| {
                let (head, tail) = protected_kana(c);
                json!({"replaced": c.replaced(&chars), "kana": c.kana, "reading": c.reading, "cost": c.cost,
                    "start": c.layout.start, "end": c.layout.end, "pre": c.layout.pre, "core": c.layout.core,
                    "post": c.layout.post, "reverted": c.layout.reverted, "head_kept": c.layout.head_kept,
                    "tail_kept": c.layout.tail_kept, "protected": [head, tail]})
            })
            .collect();
        assert_eq!(
            records.len(),
            case["candidates"].as_array().map_or(0, Vec::len),
            "{}",
            case["text"]
        );
        for (index, (ours, theirs)) in records
            .iter()
            .zip(case["candidates"].as_array().expect("配列"))
            .enumerate()
        {
            assert_eq!(ours, theirs, "{} の {index} 番目", case["text"]);
        }
        let (selected, truncated) = select_for_scoring(candidates, 150, 60);
        let selected: Vec<String> = selected.iter().map(|c| c.replaced(&chars)).collect();
        let expected: Vec<String> = case["selected"]
            .as_array()
            .expect("配列")
            .iter()
            .map(|v| text(v).to_string())
            .collect();
        assert_eq!(selected, expected);
        assert_eq!(
            json!({"plain": truncated.plain, "reverted": truncated.reverted}),
            case["truncated"]
        );
    }
}

#[test]
fn latin_scripts_match_python() {
    for case in golden()["latin_scripts"].as_array().expect("配列") {
        let chars: Vec<char> = text(&case[0]).chars().collect();
        let span = Span::new(
            case[1][0].as_u64().expect("span") as usize,
            case[1][1].as_u64().expect("span") as usize,
        );
        let scripts: Vec<&str> = latin_scripts(&chars, span).iter().map(|s| s.as_str()).collect();
        assert_eq!(json!(scripts), case[2], "{}", case[0]);
    }
}
