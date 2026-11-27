//! Python の記録との突き合わせ（乱数で作った文字列と、手書きのデータセット）。普通の `cargo test` で動く。

mod common;

use nogoji_core::pytext;

type CharPredicate = fn(char) -> bool;

#[test]
fn opcodes_match_python_difflib() {
    common::check_opcodes(&common::public_dir());
}

#[test]
fn protected_spans_match_python() {
    common::check_protected(&common::public_dir());
}

#[test]
fn split_pieces_match_python() {
    common::check_split(&common::public_dir());
}

#[test]
fn changes_match_python() {
    common::check_changes(&common::public_dir());
}

#[test]
fn stage2_filter_matches_python() {
    common::check_stage2(&common::public_dir());
}

/// 文字の分類（空白・英数字・記号）が、すべての文字で Python と同じ。
#[test]
fn character_classes_match_python_for_every_scalar_value() {
    let props = common::load(&common::public_dir(), "unicode_props");
    assert_eq!(props["unidata_version"], pytext::UNICODE_VERSION);
    let checks: [(&str, CharPredicate); 3] = [
        ("isspace", pytext::is_space),
        ("isalnum", pytext::is_alnum),
        ("symbol", pytext::is_symbol),
    ];
    for (key, predicate) in checks {
        let ranges: Vec<(u32, u32)> = serde_json::from_value(props[key].clone()).expect("範囲");
        let expected = |code: u32| ranges.iter().any(|&(low, high)| low <= code && code <= high);
        let wrong = (0..=u32::from(char::MAX))
            .filter_map(char::from_u32)
            .filter(|&ch| predicate(ch) != expected(u32::from(ch)))
            .count();
        println!("{key}: {} 文字が不一致", wrong);
        assert_eq!(wrong, 0, "{key} が Python と違う文字がある");
    }
}
