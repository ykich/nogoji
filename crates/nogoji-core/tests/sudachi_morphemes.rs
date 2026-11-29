//! sudachi.rs の形態素（表層・読み・文字位置・品詞）が、SudachiPy の記録と同じかを確かめる。
//!
//! 記録は tools/export_morphemes.py が書き出す。
//! - tests/fixtures/morphemes.json … 手書きの文と乱数の文（コミットしてある）
//! - data/golden/morphemes.json … dev のデータセットの文（非公開の評価用データを含むのでコミットしない。あれば比べる）
//!
//! あわせて、辞書を引いた結果（`SudachiReading::lookup`）も SudachiPy の `Dictionary.lookup` と比べる（tests/fixtures/lookups.json）。
//!
//! 辞書が要るので、普通の `cargo test` では動かさない。
//! 動かし方: `cargo test -p nogoji-core --test sudachi_morphemes -- --ignored --nocapture`
//! 辞書の場所は `NOGOJI_SUDACHI_DICT` で渡す（省くと eval/ の仮想環境の辞書）。
#![cfg(feature = "sudachi")]

use std::path::{Path, PathBuf};

use nogoji_core::{Morpheme, SudachiReading};
use serde_json::{json, Value};

const DICT_ENV: &str = "NOGOJI_SUDACHI_DICT";
const DEFAULT_DICT: &str = "../../eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";
const PUBLIC_RECORD: &str = "tests/fixtures/morphemes.json";
const PRIVATE_RECORD: &str = "../../data/golden/morphemes.json";
const MAX_LISTED_MISMATCHES: usize = 10;

fn dictionary_path() -> PathBuf {
    match std::env::var_os(DICT_ENV) {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_DICT),
    }
}

/// Python の記録と同じ形 `[表層, 読み, 開始, 終了, [品詞…]]` にする。
fn as_record(morpheme: &Morpheme) -> Value {
    json!([
        morpheme.surface,
        morpheme.reading,
        morpheme.start,
        morpheme.end,
        morpheme.pos
    ])
}

/// 記録の文をすべて解析して「一致した文の数/全体」を表示する。1文でも違えば失敗させる。
fn check(sudachi: &SudachiReading, path: &Path, group: &str) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
    let rows: Vec<Value> = serde_json::from_str(&text).expect("記録は JSON の配列");
    let mut mismatches = Vec::new();
    let mut morpheme_count = 0;
    for row in &rows {
        let input = row["text"].as_str().expect("text は文字列");
        let expected = &row["morphemes"];
        let actual: Vec<Value> = sudachi
            .tokenize(input)
            .expect("解析できる")
            .iter()
            .map(as_record)
            .collect();
        morpheme_count += actual.len();
        if Value::Array(actual.clone()) != *expected {
            // 文は表示しない（private の記録は非公開の評価用データの文を含むため）。位置だけを出す
            mismatches.push(format!("{group} の {} 文目", mismatches.len() + 1));
        }
    }
    println!(
        "morphemes({group}): {}/{} 文 identical（形態素 {morpheme_count} 個）",
        rows.len() - mismatches.len(),
        rows.len()
    );
    mismatches.truncate(MAX_LISTED_MISMATCHES);
    assert!(
        mismatches.is_empty(),
        "形態素が SudachiPy と違う: {}",
        mismatches.join(", ")
    );
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn sudachi_morphemes_match_sudachipy() {
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    assert!(sudachi.tokenize("").expect("空文字も解析できる").is_empty());
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    check(&sudachi, &manifest.join(PUBLIC_RECORD), "public");
    let private = manifest.join(PRIVATE_RECORD);
    if private.exists() {
        check(&sudachi, &private, "private");
    }
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn positions_are_unicode_scalar_indices() {
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    let text = "😀あ漢字";
    let morphemes = sudachi.tokenize(text).expect("解析できる");
    let chars: Vec<char> = text.chars().collect();
    for morpheme in &morphemes {
        let slice: String = chars[morpheme.start..morpheme.end].iter().collect();
        assert_eq!(slice, morpheme.surface);
    }
    assert_eq!(morphemes.last().map(|m| m.end), Some(chars.len()));
}

#[test]
fn proper_noun_is_detected_from_any_part_of_speech_level() {
    let pos = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect::<Vec<_>>();
    let morpheme = |parts: &[&str]| Morpheme {
        surface: "語".into(),
        reading: "ゴ".into(),
        start: 0,
        end: 1,
        pos: pos(parts),
    };
    assert!(morpheme(&["名詞", "固有名詞", "人名", "姓", "*", "*"]).is_proper_noun());
    assert!(!morpheme(&["名詞", "普通名詞", "一般", "*", "*", "*"]).is_proper_noun());
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn dictionary_lookups_match_sudachipy() {
    // 記録は tools/export_morphemes.py が書き出す（SudachiPy の Dictionary.lookup。手書きの語だけ）
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lookups.json");
    let text = std::fs::read_to_string(path).expect("記録を読める");
    let rows: Vec<Value> = serde_json::from_str(&text).expect("記録は JSON の配列");
    for row in &rows {
        let surface = row["surface"].as_str().expect("surface");
        let actual: Vec<Value> = sudachi
            .lookup(surface)
            .expect("引ける")
            .into_iter()
            .map(|(s, r)| json!([s, r]))
            .collect();
        assert_eq!(Value::Array(actual), row["entries"], "{surface}");
    }
    println!("lookups: {}/{} identical", rows.len(), rows.len());
    assert!(sudachi.lookup("").expect("空文字").is_empty());
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn unknown_words_are_flagged_by_sudachi_and_not_by_their_reading() {
    // sudachi.rs は辞書にない語の読みを表記と同じにする（空にしない）ので、辞書にないかは is_oov() で見る
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    let unknown = sudachi.tokenize_with_oov("Xqzvw").expect("解析");
    assert_eq!(unknown.len(), 1);
    assert!(unknown[0].1, "{unknown:?}");
    assert!(
        !unknown[0].0.reading.is_empty(),
        "辞書にない語にも読み（表記と同じ）が付く"
    );
    let known = sudachi.tokenize_with_oov("東京へ行く。").expect("解析");
    assert!(known.iter().all(|(_, oov)| !oov), "{known:?}");
    // tokenize と同じ形態素
    let plain = sudachi.tokenize("東京へ行く。").expect("解析");
    assert_eq!(plain, known.into_iter().map(|(m, _)| m).collect::<Vec<_>>());
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn every_dictionary_entry_is_visited_including_unindexed_ones() {
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    let mut count = 0;
    let mut found_word = false;
    let mut single_up = 0;
    sudachi
        .for_each_entry(|surface, reading| {
            count += 1;
            found_word |= surface == "十分" && reading == "ジュウブン";
            single_up += usize::from(surface == "上");
        })
        .expect("辞書の語を読める");
    assert!(count > 1_000_000, "{count}");
    assert!(found_word);
    // 「上」の語は、索引で引ける数（lookup）より多い（分割にだけ使う語も含むため）
    let indexed = sudachi
        .lookup("上")
        .expect("引ける")
        .iter()
        .filter(|(s, _)| s == "上")
        .count();
    assert!(single_up > indexed, "{single_up} > {indexed}");
}
