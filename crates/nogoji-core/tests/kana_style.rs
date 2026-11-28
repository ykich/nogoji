//! ひらがなにする語（`kana_style`）の表を、記録した形態素で試す（辞書が要らないので、普通の `cargo test` で動く）。
//!
//! 文と期待する出力は tests/kana_cases/mod.rs。形態素は tests/fixtures/kana_style_morphemes.json
//! （Sudachi の辞書で `kana_style_sudachi` が書き出したもの）。

mod kana_cases;

use std::collections::HashMap;
use std::path::Path;

use kana_cases::CASES;
use nogoji_core::{apply_kana_style, kana_style_edits, KanaEdit, Morpheme};
use serde_json::Value;

const FIXTURE: &str = "tests/fixtures/kana_style_morphemes.json";

/// 記録 `{文: [[表層, 読み, 開始, 終了, [品詞…]], …]}` を読む。
fn recorded() -> HashMap<String, Vec<Morpheme>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
    let rows: serde_json::Map<String, Value> = serde_json::from_str(&text).expect("記録は JSON のオブジェクト");
    rows.into_iter()
        .map(|(sentence, morphemes)| {
            let morphemes = morphemes
                .as_array()
                .expect("形態素の配列")
                .iter()
                .map(|m| Morpheme {
                    surface: m[0].as_str().expect("表層").to_string(),
                    reading: m[1].as_str().expect("読み").to_string(),
                    start: m[2].as_u64().expect("開始") as usize,
                    end: m[3].as_u64().expect("終了") as usize,
                    pos: m[4]
                        .as_array()
                        .expect("品詞")
                        .iter()
                        .map(|part| part.as_str().expect("品詞の要素").to_string())
                        .collect(),
                })
                .collect();
            (sentence, morphemes)
        })
        .collect()
}

#[test]
fn every_entry_rewrites_its_positive_sentences_and_keeps_its_negative_ones() {
    let recorded = recorded();
    let mut failures = Vec::new();
    for (input, expected) in CASES {
        let morphemes = recorded
            .get(*input)
            .unwrap_or_else(|| panic!("「{input}」の形態素が記録にない（kana_cases/mod.rs の手順で書き直す）"));
        let (output, _) = apply_kana_style(input, morphemes).expect("当てはめられる");
        if output != *expected {
            failures.push(format!("「{input}」→「{output}」（期待「{expected}」）"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} 件違う:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn edits_keep_the_conjugation_ending_and_name_the_changed_words() {
    let recorded = recorded();
    let input = "上手に出来なかった。";
    let edits = kana_style_edits(input, &recorded[input]);
    assert_eq!(
        edits,
        [KanaEdit {
            start: 3,
            end: 5,
            before: "出来".to_string(),
            after: "でき".to_string(),
        }]
    );
    let input = "いつもお世話になって居ります。";
    let edits = kana_style_edits(input, &recorded[input]);
    assert_eq!(edits.len(), 1);
    assert_eq!((edits[0].before.as_str(), edits[0].after.as_str()), ("居り", "おり"));
}

#[test]
fn text_with_nothing_to_rewrite_comes_back_unchanged() {
    let (output, edits) = apply_kana_style("", &[]).expect("空の文");
    assert_eq!(output, "");
    assert!(edits.is_empty());
}
