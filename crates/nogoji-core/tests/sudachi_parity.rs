//! sudachi.rs の読みが、SudachiPy の読み（記録）と同じかを確かめる。
//!
//! 辞書（system.dic、約 200MB）はコミットしていないので、普通の `cargo test` では動かさない。
//! 動かし方: `NOGOJI_SUDACHI_DICT=/path/to/system.dic cargo test -p nogoji-core --test sudachi_parity -- --ignored --nocapture`
//! `NOGOJI_SUDACHI_DICT` を省くと、eval/ の仮想環境に入っている sudachidict-core の辞書を使う。
#![cfg(feature = "sudachi")]

mod common;

use std::path::{Path, PathBuf};

use nogoji_core::{Reading, SudachiReading};

const DICT_ENV: &str = "NOGOJI_SUDACHI_DICT";
const DEFAULT_DICT: &str = "../../eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";
const PRIVATE_GOLDEN_DIR: &str = "../../data/golden";
const MAX_LISTED_MISMATCHES: usize = 20;

fn dictionary_path() -> PathBuf {
    match std::env::var_os(DICT_ENV) {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_DICT),
    }
}

/// 記録にある文をすべて読ませて、「一致した件数/全件」を表示する。違いがあれば失敗させる。
fn check_readings(sudachi: &SudachiReading, dir: &Path, group: &str) {
    let recorded = common::RecordedReading::load(dir);
    let mut total = 0;
    let mut mismatches = Vec::new();
    for (text, expected) in recorded.entries() {
        // 読みを求められなかった文（記録用の目印つき）は、比べる相手がない
        let Some(expected) = expected else { continue };
        total += 1;
        let actual = sudachi.reading(text);
        if actual.as_deref() != Ok(expected.as_str()) {
            mismatches.push(format!("{text:?}\n  SudachiPy  {expected:?}\n  sudachi.rs {actual:?}"));
        }
    }
    println!("readings({group}): {}/{total} identical", total - mismatches.len());
    mismatches.truncate(MAX_LISTED_MISMATCHES);
    assert!(
        mismatches.is_empty(),
        "読みが SudachiPy と違う:\n{}",
        mismatches.join("\n")
    );
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn sudachi_readings_match_sudachipy() {
    let sudachi = SudachiReading::open(&dictionary_path()).expect("辞書を開ける");
    assert_eq!(sudachi.reading("").as_deref(), Ok(""));
    check_readings(&sudachi, &common::public_dir(), "public");
    let private_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(PRIVATE_GOLDEN_DIR);
    if private_dir.join("readings.json").exists() {
        check_readings(&sudachi, &private_dir, "private");
    }
}

#[test]
fn missing_dictionary_is_an_error_not_a_panic() {
    let Err(error) = SudachiReading::open(Path::new("/nonexistent/system.dic")) else {
        panic!("存在しない辞書が開けてしまった");
    };
    assert!(
        std::error::Error::source(&error).is_some(),
        "sudachi.rs のエラーを source に持つ"
    );
}
