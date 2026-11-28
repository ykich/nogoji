//! ひらがなにする語（`kana_style`）の表を、本物の Sudachi（同梱の SudachiDict、分割単位 C）で試す。
//!
//! あわせて、tests/fixtures/kana_style_morphemes.json（`kana_style` の普通の試験が使う形態素の記録）が、
//! 今の辞書の解析と同じかを確かめる。`NOGOJI_WRITE_KANA_FIXTURE=1` なら、記録を書き直す。
//!
//! 辞書が要るので、普通の `cargo test` では動かさない。
//! 動かし方: `NOGOJI_SUDACHI_DICT=<system.dic> cargo test -p nogoji-core --test kana_style_sudachi -- --ignored --nocapture`
//! （`NOGOJI_SUDACHI_DICT` を省くと eval/ の仮想環境の辞書）
#![cfg(feature = "sudachi")]

mod kana_cases;

use std::path::{Path, PathBuf};

use kana_cases::CASES;
use nogoji_core::{apply_kana_style, Morpheme, SudachiReading};
use serde_json::{json, Map, Value};

const DICT_ENV: &str = "NOGOJI_SUDACHI_DICT";
const WRITE_ENV: &str = "NOGOJI_WRITE_KANA_FIXTURE";
const DEFAULT_DICT: &str = "../../eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";
const FIXTURE: &str = "tests/fixtures/kana_style_morphemes.json";

fn dictionary_path() -> PathBuf {
    match std::env::var_os(DICT_ENV) {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_DICT),
    }
}

fn as_record(morpheme: &Morpheme) -> Value {
    json!([
        morpheme.surface,
        morpheme.reading,
        morpheme.start,
        morpheme.end,
        morpheme.pos
    ])
}

/// 1文を1行に書く（差分を読みやすくするため）。
fn one_sentence_per_line(record: &Value) -> String {
    let rows: Vec<String> = record
        .as_object()
        .expect("オブジェクト")
        .iter()
        .map(|(sentence, morphemes)| format!("  {}: {}", Value::from(sentence.as_str()), morphemes))
        .collect();
    format!("{{\n{}\n}}\n", rows.join(",\n"))
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn every_entry_behaves_as_listed_with_the_real_dictionary() {
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    let mut record = Map::new();
    let mut failures = Vec::new();
    for (input, expected) in CASES {
        let morphemes = sudachi.tokenize(input).expect("解析できる");
        let (output, _) = apply_kana_style(input, &morphemes).expect("当てはめられる");
        if output != *expected {
            failures.push(format!("「{input}」→「{output}」（期待「{expected}」）"));
        }
        record.insert(
            (*input).to_string(),
            Value::Array(morphemes.iter().map(as_record).collect()),
        );
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let record = Value::Object(record);
    if std::env::var_os(WRITE_ENV).is_some() {
        let text = one_sentence_per_line(&record);
        std::fs::write(&path, text).expect("記録を書ける");
        println!("{} を書き直した", path.display());
    } else {
        let text = std::fs::read_to_string(&path).expect("記録を読める");
        let saved: Value = serde_json::from_str(&text).expect("記録は JSON");
        assert_eq!(saved, record, "記録が今の辞書の解析と違う（{WRITE_ENV}=1 で書き直す）");
    }
    println!(
        "kana_style: {}/{} 文が期待どおり",
        CASES.len() - failures.len(),
        CASES.len()
    );
    assert!(
        failures.is_empty(),
        "{} 件違う:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
