//! 全文ローマ字の段階が Sudachi に頼る2つの判定（表にない英単語か・文の読み）を、Python の記録
//! （tests/fixtures/romaji_full_sudachi.json。tools/export_romaji_full_sudachi.py が書き出す）と比べる。
//!
//! Sudachi の辞書が要るので、普通の `cargo test` では動かさない（`#[ignore]`。tests/models.rs と同じ）:
//!
//! ```sh
//! cargo test -p nogoji-model --test romaji_full_sudachi -- --ignored
//! ```
//!
//! 場所は `NOGOJI_SUDACHI_DICT`（省くと eval/.venv の sudachidict_core）。辞書がなければ失敗する（黙って通さない）。

use std::path::PathBuf;

use nogoji_core::SudachiReading;
use nogoji_model::romaji_full::{reading_keeping_latin, sudachi_english_word};
use serde_json::Value;

const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const DEFAULT_DICT: &str = "eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";
const RECORD: &str = include_str!("fixtures/romaji_full_sudachi.json");

fn dictionary() -> SudachiReading {
    let path = std::env::var("NOGOJI_SUDACHI_DICT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(REPO_ROOT).join(DEFAULT_DICT));
    SudachiReading::open(&path)
        .unwrap_or_else(|error| panic!("Sudachi の辞書を開けない（{}）: {error}", path.display()))
}

fn text(value: &Value) -> &str {
    value.as_str().expect("文字列")
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn english_words_and_readings_match_python() {
    let sudachi = dictionary();
    let record: Value = serde_json::from_str(RECORD).expect("記録の JSON");
    let words = record["words"].as_array().expect("配列");
    for case in words {
        let word = text(&case[0]);
        let entries = sudachi.lookup(word).expect("辞書を引く");
        assert_eq!(Value::Bool(sudachi_english_word(&entries, word)), case[1], "{word}");
    }
    let readings = record["readings"].as_array().expect("配列");
    for case in readings {
        let morphemes = sudachi.tokenize(text(&case[0])).expect("解析");
        assert_eq!(reading_keeping_latin(&morphemes), text(&case[1]), "{}", case[0]);
    }
    eprintln!("語 {} / 読み {}", words.len(), readings.len());
}
