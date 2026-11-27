//! 全文ローマ字の段階を、Python の参照実装の記録（tests/fixtures/romaji_full_golden.json）と比べる（その3。2026-11-26）。
//!
//! 大文字の語のあいだの助詞（`caps_particle_parts`）、コマンドの行（`looks_like_command_line`）、CLI のオプション
//! （`option_at`）。

mod golden_full;

use golden_full::{cases, chars, extra_words, flag, index, spellings_named, table_of, text, with_extra};
use nogoji_model::romaji_full::command::looks_like_command_line;
use nogoji_model::romaji_full::runs::caps_particle_parts;
use nogoji_model::romaji_full::spacing::option_at;
use serde_json::{json, Value};

#[test]
fn caps_particle_parts_match_python() {
    for case in cases("caps_particle") {
        let token = chars(&case[0]);
        let spellings = spellings_named(text(&case[2]));
        let words = extra_words(&case[3]);
        let found = with_extra(&words, |english| {
            caps_particle_parts(&token, &spellings, english, case[1].as_str(), case[5].as_str())
        })
        .expect("判定");
        let found =
            found.map(|parts| Value::Array(parts.iter().map(|p| json!([p.start, p.end, p.kind.as_str()])).collect()));
        assert_eq!(found.unwrap_or(Value::Null), case[4], "{case}");
    }
}

#[test]
fn command_lines_match_python() {
    let table = table_of(&json!("@bundled"));
    for case in cases("command_line") {
        assert_eq!(
            looks_like_command_line(text(&case[0]), &table),
            flag(&case[1]),
            "{case}"
        );
    }
}

#[test]
fn options_match_python() {
    for case in cases("option_at") {
        let found = option_at(&chars(&case[0]), index(&case[1]), flag(&case[2]));
        assert_eq!(found, flag(&case[3]), "{case}");
    }
}
