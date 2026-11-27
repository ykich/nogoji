//! 左右に並べる表示用のモデルの振る舞い（例文はこのテスト用に作ったもの）。

use nogoji_core::{side_by_side, CharRange, DiffRow, SideBySideDiff, COLLAPSE_MIN_TOTAL_LINES, CONTEXT_LINES};

fn numbered(count: usize) -> Vec<String> {
    (1..=count).map(|number| format!("{number}行目のぶんしょう")).collect()
}

fn with_change(lines: &[String], index: usize, replacement: &str) -> Vec<String> {
    let mut changed = lines.to_vec();
    changed[index] = replacement.to_string();
    changed
}

#[test]
fn identical_text_is_all_unchanged() {
    let diff = side_by_side("いち\nに", "いち\nに");
    let expected = vec![
        DiffRow::Unchanged {
            left_line: 1,
            right_line: 1,
            text: "いち".into(),
        },
        DiffRow::Unchanged {
            left_line: 2,
            right_line: 2,
            text: "に".into(),
        },
    ];
    assert_eq!(
        diff,
        SideBySideDiff {
            rows: expected,
            total_lines: 2,
            collapsed: false,
            trailing_newline_changed: false,
        }
    );
}

#[test]
fn changed_line_reports_character_ranges_on_both_sides() {
    let diff = side_by_side("😀きょうはあめてす\nおわり", "😀きょうはあめです\nおわり");
    let expected = DiffRow::Changed {
        left_line: 1,
        right_line: 1,
        left: "😀きょうはあめてす".into(),
        right: "😀きょうはあめです".into(),
        // 絵文字も1文字として数える（UTF-16 なら 8〜9 になる位置）
        left_ranges: vec![CharRange { start: 7, end: 8 }],
        right_ranges: vec![CharRange { start: 7, end: 8 }],
    };
    assert_eq!(diff.rows[0], expected);
    assert!(matches!(
        diff.rows[1],
        DiffRow::Unchanged {
            left_line: 2,
            right_line: 2,
            ..
        }
    ));
}

fn ranges_of(diff: &SideBySideDiff) -> (Vec<CharRange>, Vec<CharRange>) {
    let DiffRow::Changed {
        left_ranges,
        right_ranges,
        ..
    } = &diff.rows[0]
    else {
        panic!("Changed になるはず: {:?}", diff.rows[0]);
    };
    (left_ranges.clone(), right_ranges.clone())
}

#[test]
fn insertion_inside_a_line_marks_the_position_on_the_left_with_an_empty_range() {
    let diff = side_by_side("ありがとございます", "ありがとうございます");
    assert_eq!(
        ranges_of(&diff),
        (
            vec![CharRange { start: 4, end: 4 }],
            vec![CharRange { start: 4, end: 5 }]
        )
    );
    let at_the_end = side_by_side("ab", "abc");
    assert_eq!(
        ranges_of(&at_the_end),
        (
            vec![CharRange { start: 2, end: 2 }],
            vec![CharRange { start: 2, end: 3 }]
        )
    );
}

#[test]
fn deletion_inside_a_line_marks_the_position_on_the_right_with_an_empty_range() {
    let diff = side_by_side("abc", "ab");
    assert_eq!(
        ranges_of(&diff),
        (
            vec![CharRange { start: 2, end: 3 }],
            vec![CharRange { start: 2, end: 2 }]
        )
    );
}

#[test]
fn trailing_newline_change_is_reported_separately_from_rows() {
    let added = side_by_side("a", "a\n");
    let removed = side_by_side("a\n", "a");
    for diff in [&added, &removed] {
        assert!(diff.trailing_newline_changed);
        assert!(diff.rows.iter().all(|row| matches!(row, DiffRow::Unchanged { .. })));
    }
    // 改行の種類の違い（CRLF と LF）は、変わったことにしない
    assert!(!side_by_side("a\r\n", "a\n").trailing_newline_changed);
    assert!(!side_by_side("a\n", "b\n").trailing_newline_changed);
    assert!(!side_by_side("", "").trailing_newline_changed);
}

#[test]
fn added_and_removed_lines_keep_their_own_line_numbers() {
    let diff = side_by_side("あ\nい\nう", "あ\nう\nえ");
    let expected = vec![
        DiffRow::Unchanged {
            left_line: 1,
            right_line: 1,
            text: "あ".into(),
        },
        DiffRow::Removed {
            left_line: 2,
            text: "い".into(),
        },
        DiffRow::Unchanged {
            left_line: 3,
            right_line: 2,
            text: "う".into(),
        },
        DiffRow::Added {
            right_line: 3,
            text: "え".into(),
        },
    ];
    assert_eq!(diff.rows, expected);
}

#[test]
fn replaced_block_pairs_lines_in_order_and_leaves_the_rest_added() {
    let diff = side_by_side("かきく", "かきぐ\nさしす");
    assert!(matches!(
        diff.rows[0],
        DiffRow::Changed {
            left_line: 1,
            right_line: 1,
            ..
        }
    ));
    assert_eq!(
        diff.rows[1],
        DiffRow::Added {
            right_line: 2,
            text: "さしす".into()
        }
    );
}

#[test]
fn line_ending_kinds_are_not_differences_and_no_trailing_empty_line() {
    let diff = side_by_side("あ\r\nい\rう\n", "あ\nい\nう");
    assert_eq!(diff.total_lines, 3);
    assert!(diff.rows.iter().all(|row| matches!(row, DiffRow::Unchanged { .. })));
    assert_eq!(side_by_side("", "").rows, vec![]);
}

#[test]
fn twenty_lines_are_shown_in_full() {
    let lines = numbered(COLLAPSE_MIN_TOTAL_LINES);
    let diff = side_by_side(&lines.join("\n"), &with_change(&lines, 9, "かわった").join("\n"));
    assert_eq!((diff.total_lines, diff.collapsed, diff.rows.len()), (20, false, 20));
}

#[test]
fn more_than_twenty_lines_collapse_to_changes_with_one_line_of_context() {
    let lines = numbered(COLLAPSE_MIN_TOTAL_LINES + 5);
    let diff = side_by_side(&lines.join("\n"), &with_change(&lines, 9, "かわった").join("\n"));
    assert_eq!((diff.total_lines, diff.collapsed), (25, true));
    assert_eq!(diff.rows.len(), 3 + 2 * CONTEXT_LINES - 1 + 1);
    assert_eq!(diff.rows[0], DiffRow::Collapsed { lines: 8 });
    assert!(matches!(diff.rows[1], DiffRow::Unchanged { left_line: 9, .. }));
    assert!(matches!(
        diff.rows[2],
        DiffRow::Changed {
            left_line: 10,
            right_line: 10,
            ..
        }
    ));
    assert!(matches!(diff.rows[3], DiffRow::Unchanged { left_line: 11, .. }));
    assert_eq!(diff.rows[4], DiffRow::Collapsed { lines: 14 });
}

#[test]
fn neighbouring_changes_share_context_and_edges_have_no_marker() {
    let lines = numbered(30);
    let fixed = with_change(&with_change(&lines, 0, "せんとう"), 2, "みっつめ");
    let diff = side_by_side(&lines.join("\n"), &fixed.join("\n"));
    // 1行目・3行目が変更、2行目と4行目が前後の行、残り 26 行をたたむ
    assert_eq!(diff.rows.len(), 5);
    assert!(matches!(diff.rows[0], DiffRow::Changed { left_line: 1, .. }));
    assert!(matches!(diff.rows[1], DiffRow::Unchanged { left_line: 2, .. }));
    assert_eq!(diff.rows[4], DiffRow::Collapsed { lines: 26 });
}

#[test]
fn long_text_without_changes_collapses_to_one_marker() {
    let text = numbered(40).join("\n");
    assert_eq!(side_by_side(&text, &text).rows, vec![DiffRow::Collapsed { lines: 40 }]);
}

#[test]
fn rows_serialize_with_a_kind_tag_for_the_typescript_side() {
    let diff = side_by_side("かきく\nけ", "かきぐ\nけ");
    let json = serde_json::to_value(&diff).expect("JSON にできる");
    assert_eq!(json["rows"][0]["kind"], "changed");
    assert_eq!(
        json["rows"][0]["left_ranges"][0],
        serde_json::json!({"start": 2, "end": 3})
    );
    assert_eq!(
        json["rows"][1],
        serde_json::json!({"kind": "unchanged", "left_line": 2, "right_line": 2, "text": "け"})
    );
    assert_eq!(json["trailing_newline_changed"], false);
    let back: SideBySideDiff = serde_json::from_value(json).expect("JSON から戻せる");
    assert_eq!(back, diff);
}
