//! 全文ローマ字の段階の記録（tests/fixtures/romaji_full_golden.json）を読む試験の道具。
//!
//! 記録は tools/export_romaji_full_golden.py が書き出す（例の文は eval/tests の入力と手書き。乱数の例は種を固定）。

#![allow(dead_code)]

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;

use nogoji_core::ReadingError;
use nogoji_model::romaji_full::runs::Spellings;
use nogoji_model::romaji_full::segment::ExtraWord;
use nogoji_model::romaji_full::table::{bundled_table, EnglishTable};
use nogoji_model::romaji_full::user_words::parse_user_word_lines;
use nogoji_model::romaji_full::{FullFixer, Reader, RomajiFullOutput, UserWordTables};
use nogoji_model::zenz_text::{INPUT_TAG, OUTPUT_TAG};
use nogoji_model::{KanaKanjiModel, ModelError};
use serde_json::Value;

const GOLDEN: &str = include_str!("../fixtures/romaji_full_golden.json");
/// 記録の中で同梱の表を指す名前
const BUNDLED: &str = "@bundled";
/// 記録の中で、英単語かを見る関数の代わり（記録の "fake_english" の語。Python の FAKE_ENGLISH）を指す名前
const FAKE_WORDS: &str = "@fake";
pub const TOLERANCE: f64 = 1e-9;

/// 記録（1回だけ読む）。
pub fn golden() -> &'static Value {
    static GOLDEN_VALUE: OnceLock<Value> = OnceLock::new();
    GOLDEN_VALUE.get_or_init(|| serde_json::from_str(GOLDEN).expect("記録の JSON"))
}

pub fn cases(key: &str) -> &'static [Value] {
    golden()[key]
        .as_array()
        .unwrap_or_else(|| panic!("記録に {key} がない"))
}

pub fn text(value: &Value) -> &str {
    value.as_str().expect("文字列")
}

pub fn chars(value: &Value) -> Vec<char> {
    text(value).chars().collect()
}

pub fn index(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("番号")).expect("番号")
}

pub fn flag(value: &Value) -> bool {
    value.as_bool().expect("真偽")
}

pub fn number(value: &Value) -> f64 {
    value.as_f64().expect("数")
}

pub fn assert_close(ours: f64, theirs: &Value, context: &str) {
    let theirs = number(theirs);
    assert!((ours - theirs).abs() < TOLERANCE, "{context}: {ours} != {theirs}");
}

/// 記録の表記の集まりの名前（none・test・table）の集まり。
pub fn spellings_named(name: &str) -> Spellings {
    match name {
        "none" => Spellings::new(),
        "test" => ["GitHub", "iPhone", "Slack", "macOS", "Go", "Mac", "iOS"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        "table" => bundled_table().spellings(),
        other => panic!("表記の集まりの名前が不正: {other}"),
    }
}

/// 記録の表: "@bundled" なら同梱の表、そうでなければ {打ち方: 表記}。
pub fn table_of(value: &Value) -> EnglishTable {
    if value.as_str() == Some(BUNDLED) {
        return bundled_table().clone();
    }
    let map = value.as_object().expect("表");
    EnglishTable::from_pairs(map.iter().map(|(k, v)| (k.clone(), text(v).to_string())))
}

/// 記録の extra_word（語の並び、"@fake"、または null）。
pub fn extra_words(value: &Value) -> Option<BTreeSet<String>> {
    if value.as_str() == Some(FAKE_WORDS) {
        return Some(cases("fake_english").iter().map(|w| text(w).to_string()).collect());
    }
    value
        .as_array()
        .map(|words| words.iter().map(|w| text(w).to_string()).collect())
}

/// `words` を引く関数（`None` なら関数なし）を `body` に渡す。
pub fn with_extra<T>(words: &Option<BTreeSet<String>>, body: impl FnOnce(ExtraWord) -> T) -> T {
    let lookup = |word: &str| -> Result<bool, ReadingError> { Ok(words.as_ref().is_some_and(|w| w.contains(word))) };
    let extra: ExtraWord = words
        .as_ref()
        .map(|_| &lookup as &dyn Fn(&str) -> Result<bool, ReadingError>);
    body(extra)
}

/// 記録の仕様どおりの偽のモデル（Python の SpecModel）。greedy は読みを conversions で引き、採点は字ごとの重みの和の
/// 符号を変えたもの。
pub struct SpecModel {
    conversions: HashMap<String, String>,
    latin: f64,
    katakana: Option<f64>,
    other: f64,
}

impl SpecModel {
    pub fn from_spec(spec: &Value) -> Self {
        let conversions = spec["conversions"]
            .as_object()
            .expect("変換")
            .iter()
            .map(|(k, v)| (k.clone(), text(v).to_string()))
            .collect();
        let weights = &spec["weights"];
        Self {
            conversions,
            latin: number(&weights["latin"]),
            katakana: weights.get("katakana").and_then(Value::as_f64),
            other: number(&weights["other"]),
        }
    }

    fn weight(&self, ch: char) -> f64 {
        if ch.is_ascii_alphabetic() {
            return self.latin;
        }
        match self.katakana {
            Some(weight) if ('ァ'..='ヺ').contains(&ch) => weight,
            _ => self.other,
        }
    }
}

impl KanaKanjiModel for SpecModel {
    fn score_outputs(&mut self, _prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        Ok(outputs
            .iter()
            .map(|o| -o.chars().map(|ch| self.weight(ch)).sum::<f64>())
            .collect())
    }

    fn beam(&mut self, _prompt: &str, _width: usize, _max: usize) -> Result<Vec<(String, f64)>, ModelError> {
        Ok(Vec::new())
    }

    fn greedy(&mut self, prompt: &str, _max: usize, _cancel: &AtomicBool) -> Result<Option<String>, ModelError> {
        let reading = prompt
            .split(INPUT_TAG)
            .nth(1)
            .map(|rest| rest.trim_end_matches(OUTPUT_TAG))
            .unwrap_or_default();
        Ok(Some(
            self.conversions
                .get(reading)
                .cloned()
                .unwrap_or_else(|| reading.to_string()),
        ))
    }
}

fn reader_of(spec: &Value) -> Option<HashMap<String, String>> {
    spec["reader"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), text(v).to_string())).collect())
}

/// 記録の語の行のリスト（null なら空）から、`base` の表に当てる利用者の語の表を作る（Python の
/// `with_user_words(parse_user_words(lines))`）。
pub fn user_tables(lines: &Value, base: &EnglishTable) -> UserWordTables {
    let lines: Vec<&str> = lines
        .as_array()
        .map(|l| l.iter().map(text).collect())
        .unwrap_or_default();
    UserWordTables::new(&parse_user_word_lines(lines), base)
}

/// 記録の fix の例1つを、偽のモデルで直す（閾値は `threshold`）。spec に "user_words" があれば、その語を当てる。
pub fn fix_case(case: &Value, threshold: f64) -> RomajiFullOutput {
    let spec = &case["spec"];
    let mut model = SpecModel::from_spec(spec);
    let table = table_of(&spec["table"]);
    let words = extra_words(&spec["extra"]);
    let reader_map = reader_of(spec);
    let read = |t: &str| -> Result<String, ReadingError> {
        Ok(reader_map
            .as_ref()
            .and_then(|m| m.get(t).cloned())
            .unwrap_or_else(|| t.to_string()))
    };
    let reader: Reader = reader_map
        .as_ref()
        .map(|_| &read as &dyn Fn(&str) -> Result<String, ReadingError>);
    let cancel = AtomicBool::new(false);
    let source = text(&case["source"]);
    let user = spec.get("user_words").map(|lines| user_tables(lines, &table));
    with_extra(&words, |extra| {
        let mut fixer = FullFixer::new(&mut model, &table, extra, reader, &cancel);
        if let Some(user) = &user {
            fixer = fixer.with_user_words(user);
        }
        fixer.fix(source, threshold)
    })
    .expect("直せる")
}

/// 数は差 `TOLERANCE` まで、ほかは同じであることを確かめる（鍵の集まりも同じ）。
pub fn assert_json_close(ours: &Value, theirs: &Value, context: &str) {
    match (ours, theirs) {
        (Value::Number(a), Value::Number(b)) => {
            assert_close(number(&Value::Number(a.clone())), &Value::Number(b.clone()), context)
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{context}: 長さ {ours} / {theirs}");
            for (x, y) in a.iter().zip(b) {
                assert_json_close(x, y, context);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            let keys = |m: &serde_json::Map<String, Value>| m.keys().cloned().collect::<BTreeSet<_>>();
            assert_eq!(keys(a), keys(b), "{context}: 鍵");
            for (key, value) in a {
                assert_json_close(value, &b[key], &format!("{context}.{key}"));
            }
        }
        _ => assert_eq!(ours, theirs, "{context}"),
    }
}
