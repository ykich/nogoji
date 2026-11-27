//! 節の読み方の試験。例は Python の eval/tests（test_romaji_full_segment・_symbols・_names）と同じ。

use super::*;
use crate::romaji_full::kana::is_readable;

fn table(pairs: &[(&str, &str)]) -> EnglishTable {
    EnglishTable::from_pairs(pairs.iter().copied())
}

fn keys(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| w.to_string()).collect()
}

#[test]
fn bundled_table_and_sections_load() {
    check_bundled().expect("同梱の表");
    let sections = bundled_sections();
    assert!(sections.tool_names.contains("git") && sections.command_words.contains("run"));
    assert_eq!(sections.symbol_names.get("next.js"), Some("Next.js"));
    assert_eq!(sections.multi_word_names.get("google drive"), Some("Google Drive"));
    // 道具の名前で始まる2語以上の名前は入れない（コマンドの形 Q5 とぶつかる）
    let first_word = |key: &str| key.split(' ').next().unwrap_or_default().to_string();
    assert!(!sections
        .multi_word_names
        .entries()
        .any(|(key, _)| sections.tool_names.contains(&first_word(key))));
    assert!(!bundled_table().contains("next.js") && !bundled_table().contains("google drive"));
}

#[test]
fn romaji_readable_keys_are_listed() {
    let readable: BTreeSet<String> = bundled_table()
        .entries()
        .map(|(key, _)| key)
        .filter(|key| is_readable(&key.chars().collect::<Vec<_>>()))
        .map(str::to_string)
        .collect();
    assert_eq!(readable, keys(&ROMAJI_READABLE_KEYS));
}

#[test]
fn sections_read_bracketed_markers() {
    let text = "# 名前\ngithub\tGitHub\n# [ツール] 説明\ngit\tGit\n# 説明の続き\nnpm\tnpm\n# [/ツール]\n\
                # [コマンド]\nrun\trun\n# [/コマンド]\n";
    let words = table(&[("github", "GitHub"), ("git", "Git"), ("npm", "npm"), ("run", "run")]);
    let sections = parse_sections(text, &words).expect("節");
    assert_eq!(sections[TOOL_SECTION], keys(&["git", "npm"]));
    assert_eq!(sections[COMMAND_SECTION], keys(&["run"]));
    // 名前の前後の空白は除く。終わりの印の後の行はどの節にも入らない
    let text = "# [ ツール ] 説明\ngit\tGit\n# [/ツール]\nnpm\tnpm\n";
    let sections = parse_sections(text, &table(&[("git", "Git"), ("npm", "npm")])).expect("節");
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[TOOL_SECTION], keys(&["git"]));
}

#[test]
fn sections_reject_bad_markers() {
    let words = table(&[("git", "Git")]);
    let check = |text: &str| parse_sections(text, &words).expect_err(text);
    assert!(matches!(
        check("# [ツール]\ngit\tGit\n"),
        TableError::UnclosedSection { .. }
    ));
    assert!(matches!(
        check("# [なにか]\ngit\tGit\n# [/なにか]\n"),
        TableError::UnknownSection { .. }
    ));
    assert!(matches!(
        check("# [ツール]\n# [/ツール]\n"),
        TableError::EmptySection { .. }
    ));
    assert!(matches!(
        check("# [ツール]\nfoo\tfoo\n# [/ツール]\n"),
        TableError::SectionWordNotInTable { .. }
    ));
    assert!(matches!(
        check("# [ツール]\ngit\tGit\n# [/コマンド]\n"),
        TableError::SectionEndMismatch { .. }
    ));
    assert!(matches!(
        check("# [ツール]\ngit\tGit\n# [コマンド]\n"),
        TableError::NestedSection { .. }
    ));
    let twice = "# [ツール]\ngit\tGit\n# [/ツール]\n# [ツール]\ngit\tGit\n# [/ツール]\n";
    assert!(matches!(check(twice), TableError::DuplicateSection { .. }));
    assert!(matches!(check("# [/ツール]\n"), TableError::SectionEndMismatch { .. }));
    assert!(matches!(check("# [/]\n"), TableError::UnknownSection { .. }));
}

#[test]
fn markers_match_the_python_pattern() {
    let marker = |line: &str| section_marker(line).map(|m| (m.closing, m.name));
    assert_eq!(marker("# [ツール] 説明"), Some((false, "ツール".to_string())));
    assert_eq!(marker("#[/記号]"), Some((true, "記号".to_string())));
    assert_eq!(marker("# [/]"), Some((false, "/".to_string())));
    assert_eq!(marker("# []"), None);
    assert_eq!(marker("# [ツール"), None);
    assert_eq!(marker("ツール]"), None);
}

const SYMBOL_TEXT: &str = "github\tGitHub\n# [記号] 説明\nnext.js\tNext.js\nwi-fi\tWi-Fi\n# [/記号]\nslack\tSlack\n";

#[test]
fn symbol_rows_are_split_from_the_table() {
    let words = parse_table(SYMBOL_TEXT).expect("表");
    assert_eq!(words, table(&[("github", "GitHub"), ("slack", "Slack")]));
    let names = parse_symbol_names(SYMBOL_TEXT).expect("記号の名前");
    assert_eq!(names, table(&[("next.js", "Next.js"), ("wi-fi", "Wi-Fi")]));
    let sections = parse_sections(SYMBOL_TEXT, &words).expect("節");
    assert_eq!(sections[SYMBOL_SECTION], keys(&["next.js", "wi-fi"]));
    assert!(parse_table("next.js\tNext.js\n").is_err());
}

#[test]
fn symbol_rows_are_validated() {
    for text in [
        "# [記号]\nnext.js\tNext.js\nslack\tSlack\n# [/記号]\n",
        "# [記号]\nnext/js\tNext/js\n# [/記号]\n",
        "# [記号]\nnext js\tNext js\n# [/記号]\n",
        "# [記号]\nnext.js\tNext.JS.\n# [/記号]\n",
        "# [記号]\nnext.js\tNext.js\nnext.js\tNext.js\n# [/記号]\n",
        "# [記号]\n.-+\t.-+\n# [/記号]\n",
        "# [記号]\nNext.js\tNext.js\n# [/記号]\n",
        "# [記号]\n-4o\t-4o\n# [/記号]\n",
        "# [記号]\nfoo.\tfoo.\n# [/記号]\n",
        "# [記号]\na..b\ta..b\n# [/記号]\n",
        "# [記号]\na--b\ta--b\n# [/記号]\n",
        "# [記号]\nnext.js\n# [/記号]\n",
    ] {
        assert!(parse_table(text).expect("表").is_empty(), "{text:?}");
        assert!(parse_symbol_names(text).is_err(), "{text:?}");
    }
}

const NAME_TEXT: &str = "google\tGoogle\n# [複数語] 説明\ngoogle drive\tGoogle Drive\n\
                         visual studio code\tVisual Studio Code\n# [/複数語]\nslack\tSlack\n";

#[test]
fn multi_word_names_are_read_from_their_own_section() {
    let names = parse_multi_word_names(NAME_TEXT).expect("名前");
    let expected = table(&[
        ("google drive", "Google Drive"),
        ("visual studio code", "Visual Studio Code"),
    ]);
    assert_eq!(names, expected);
    let words = parse_table(NAME_TEXT).expect("表");
    assert_eq!(words, table(&[("google", "Google"), ("slack", "Slack")]));
    assert!(parse_symbol_names(NAME_TEXT).expect("記号").is_empty());
    let sections = parse_sections(NAME_TEXT, &words).expect("節");
    assert_eq!(
        sections[MULTI_WORD_SECTION],
        keys(&["google drive", "visual studio code"])
    );
}

#[test]
fn multi_word_rows_are_validated() {
    for row in [
        "drive\tDrive",
        "google  drive\tGoogle  Drive",
        "google drive \tGoogle Drive ",
        "power bi2\tPower BI2",
        "next.js app\tNext.js App",
        "Google drive\tGoogle Drive",
        "google drive\tGoogleDrive",
        "google drive\tGoogle Drives",
        "google drive\tGoogle-Drive",
    ] {
        let text = format!("# [複数語]\n{row}\n# [/複数語]\n");
        assert!(parse_table(&text).expect("表").is_empty(), "{row:?}");
        assert!(parse_multi_word_names(&text).is_err(), "{row:?}");
    }
    let twice = "# [複数語]\ngoogle drive\tGoogle Drive\ngoogle drive\tGoogle Drive\n# [/複数語]\n";
    assert!(matches!(
        parse_multi_word_names(twice),
        Err(TableError::DuplicateKey { .. })
    ));
    assert!(parse_table("google drive\tGoogle Drive\n").is_err());
}
