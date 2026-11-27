//! Python の記録（eval/nogoji_eval/export_golden.py が書き出した JSON）と Rust の結果を比べる部品。
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use nogoji_core::difflib::opcodes;
use nogoji_core::{
    changes, filter_edits, final_output, is_wrapped_output, normalize_output, protected_spans, split_pieces,
    split_sentence_spans, FilterOptions, Reading, ReadingError, SplitMode, Strictness,
};
use serde_json::{json, Value};

const MAX_LISTED_MISMATCHES: usize = 5;
const PRODUCTION_MAX_EDIT_CHARS: usize = 2;

pub fn public_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn load(dir: &Path, name: &str) -> Value {
    let path = dir.join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn text<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().unwrap_or_else(|| panic!("{key} が文字列でない"))
}

/// 記録1件ごとに expected と actual を比べ、「一致した件数/全件」を表示する。1件でも違えば失敗させる。
fn compare(group: &str, cases: &[Value], run: impl Fn(&Value) -> (Value, Value)) {
    let mut mismatches = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let (expected, actual) = run(case);
        if expected != actual {
            mismatches.push(format!("[{index}] 入力 {case}\n  Python {expected}\n  Rust   {actual}"));
        }
    }
    println!("{group}: {}/{} identical", cases.len() - mismatches.len(), cases.len());
    mismatches.truncate(MAX_LISTED_MISMATCHES);
    assert!(
        mismatches.is_empty(),
        "{group} が Python と違う:\n{}",
        mismatches.join("\n")
    );
}

fn cases(dir: &Path, name: &str) -> Vec<Value> {
    load(dir, name).as_array().expect("記録は配列").clone()
}

pub fn check_opcodes(dir: &Path) {
    compare("opcodes", &cases(dir, "opcodes"), |case| {
        let a: Vec<char> = text(case, "a").chars().collect();
        let b: Vec<char> = text(case, "b").chars().collect();
        let actual: Vec<Value> = opcodes(&a, &b)
            .iter()
            .map(|op| json!([op.tag.as_str(), op.i1, op.i2, op.j1, op.j2]))
            .collect();
        (case["opcodes"].clone(), Value::Array(actual))
    });
}

pub fn check_protected(dir: &Path) {
    compare("protected_spans", &cases(dir, "protected"), |case| {
        let actual: Vec<Value> = protected_spans(text(case, "text"))
            .iter()
            .map(|s| json!([s.start, s.end]))
            .collect();
        (case["spans"].clone(), Value::Array(actual))
    });
}

pub fn check_split(dir: &Path) {
    let all = cases(dir, "split");
    for mode in ["none", "lines", "sentences"] {
        compare(&format!("split_pieces({mode})"), &all, |case| {
            let parsed: SplitMode = mode.parse().expect("分け方");
            let actual: Vec<Value> = split_pieces(text(case, "text"), parsed)
                .iter()
                .map(|piece| json!([piece.text, piece.send]))
                .collect();
            (case[mode].clone(), Value::Array(actual))
        });
    }
    let single_lines: Vec<Value> = all
        .into_iter()
        .filter(|case| !case["sentence_spans"].is_null())
        .collect();
    compare("split_sentence_spans", &single_lines, |case| {
        let actual: Vec<Value> = split_sentence_spans(text(case, "text"))
            .iter()
            .map(|s| json!([s.start, s.end]))
            .collect();
        (case["sentence_spans"].clone(), Value::Array(actual))
    });
}

pub fn check_changes(dir: &Path) {
    compare("changes", &cases(dir, "changes"), |case| {
        let actual: Vec<Value> = changes(text(case, "before"), text(case, "after"))
            .iter()
            .map(|e| json!([e.start, e.end, e.replacement]))
            .collect();
        (case["changes"].clone(), Value::Array(actual))
    });
}

/// 記録にある「文 → 読み」をそのまま返す。記録にない文を尋ねられたら、その文を覚えておく
/// （Rust が Python と違う文の読みを尋ねた、という食い違いを見つけるため）。
pub struct RecordedReading {
    readings: HashMap<String, Option<String>>,
    pub misses: Mutex<Vec<String>>,
}

impl RecordedReading {
    pub fn load(dir: &Path) -> Self {
        let readings = serde_json::from_value(load(dir, "readings")).expect("readings の形");
        Self {
            readings,
            misses: Mutex::new(Vec::new()),
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = (&String, &Option<String>)> {
        self.readings.iter()
    }
}

impl Reading for RecordedReading {
    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        match self.readings.get(text) {
            Some(Some(reading)) => Ok(reading.clone()),
            Some(None) => Err(ReadingError::new("記録で、読みを求められなかった文")),
            None => {
                self.misses.lock().expect("記録の鍵").push(text.to_string());
                Err(ReadingError::new("記録にない文"))
            }
        }
    }
}

fn final_value(case: &Value, config: &Value, reading: &RecordedReading) -> Value {
    let strictness = match text(config, "variant") {
        "strict" => Strictness::Strict(reading),
        _ => Strictness::Standard,
    };
    let max_edit_chars = config["max_edit_chars"].as_u64().expect("上限") as usize;
    let options = FilterOptions {
        max_edit_chars,
        strictness,
    };
    let outcome = final_output(text(case, "text"), text(case, "llm_output"), &options).expect("final_output");
    let kept: Vec<Value> = outcome
        .kept
        .iter()
        .map(|e| json!([e.start, e.end, e.before, e.after]))
        .collect();
    let reverted: Vec<Value> = outcome
        .reverted
        .iter()
        .map(|r| json!([r.start, r.end, r.before, r.after, r.reason.as_str()]))
        .collect();
    json!({
        "variant": config["variant"], "max_edit_chars": config["max_edit_chars"],
        "output": outcome.text, "kept": kept, "reverted": reverted, "wrapped": outcome.is_wrapped(),
    })
}

fn direct_value(case: &Value) -> Value {
    if case["normalized"].as_str() == Some("") {
        return Value::Null;
    }
    let result =
        filter_edits(text(case, "text"), text(case, "normalized"), &FilterOptions::default()).expect("filter_edits");
    let kept: Vec<Value> = result
        .kept
        .iter()
        .map(|e| json!([e.start, e.end, e.replacement]))
        .collect();
    let reverted: Vec<Value> = result
        .reverted
        .iter()
        .map(|r| json!([r.edit.start, r.edit.end, r.edit.replacement, r.reason.as_str()]))
        .collect();
    json!({"output": result.text, "kept": kept, "reverted": reverted})
}

pub fn check_stage2(dir: &Path) {
    let all = cases(dir, "stage2");
    let reading = RecordedReading::load(dir);
    compare("normalize_output", &all, |case| {
        let actual = normalize_output(text(case, "text"), text(case, "llm_output"));
        (case["normalized"].clone(), json!(actual))
    });
    compare("is_wrapped_output", &all, |case| {
        let actual = is_wrapped_output(text(case, "text"), text(case, "normalized"), PRODUCTION_MAX_EDIT_CHARS);
        (case["wrapped"].clone(), json!(actual))
    });
    compare("filter_edits(N=2, direct)", &all, |case| {
        (case.get("direct").cloned().unwrap_or(Value::Null), direct_value(case))
    });
    let config_count = all
        .first()
        .map_or(0, |case| case["final"].as_array().map_or(0, Vec::len));
    for index in 0..config_count {
        let config = &all[0]["final"][index];
        let group = format!(
            "filter final_output({}, N={})",
            text(config, "variant"),
            config["max_edit_chars"]
        );
        compare(&group, &all, |case| {
            (
                case["final"][index].clone(),
                final_value(case, &case["final"][index], &reading),
            )
        });
    }
    let misses = reading.misses.lock().expect("記録の鍵");
    assert!(
        misses.is_empty(),
        "Python が尋ねていない文の読みを尋ねた: {:?}",
        &misses[..misses.len().min(3)]
    );
}
