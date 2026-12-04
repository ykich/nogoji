//! The words below (Zenn, Hono, Kibako) are made up for these tests.

use super::*;

/// A file with a header, a comment, a blank line, an unusable line, a CRLF
/// line and a line that is not UTF-8.
const MIXED: &[u8] = b"# header\n\nZenn\n# Hono\nde\nHono Router\r\n\xff\xfe bad\nHono.js\n";

fn entries(bytes: &[u8]) -> Vec<String> {
    WordList::of(&parse(bytes).expect("within the limit"), None).entries
}

fn added(current: Option<&[u8]>, word: &str) -> Vec<u8> {
    with_word_added(current, word).expect("added")
}

// --- add -------------------------------------------------------------------

#[test]
fn add_appends_one_line_and_keeps_every_other_byte() {
    let bytes = added(Some(MIXED), "Kibako");
    assert_eq!(&bytes[..MIXED.len()], MIXED);
    assert_eq!(&bytes[MIXED.len()..], b"Kibako\n");
    assert_eq!(
        entries(&bytes),
        ["Zenn", "Hono Router", "Hono.js", "Kibako"]
    );
}

#[test]
fn add_after_a_last_line_without_newline_starts_a_new_line() {
    assert_eq!(added(Some(b"# c\nZenn"), "Hono"), b"# c\nZenn\nHono\n");
    assert_eq!(added(Some(b""), "Hono"), b"Hono\n");
}

#[test]
fn add_writes_the_trimmed_word() {
    assert_eq!(
        added(Some(b"Zenn\n"), "  Hono Router \u{3000}"),
        b"Zenn\nHono Router\n"
    );
}

#[test]
fn add_to_a_missing_file_starts_from_the_reader_header() {
    let bytes = added(None, "Zenn");
    let expected = format!("{}Zenn\n", header());
    assert_eq!(bytes, expected.as_bytes());
    assert_eq!(entries(&bytes), ["Zenn"]);
}

#[test]
fn the_word_written_is_an_entry_when_read_back() {
    for word in ["Kibako", "Kibako Box", "Kibako.js", "Vue3", "C++"] {
        let before = parse(MIXED).expect("parse").len();
        let words = parse(&added(Some(MIXED), word)).expect("parse");
        assert_eq!(words.len(), before + 1, "{word}");
        assert!(words.entries().any(|(_, entry)| entry == word), "{word}");
    }
}

fn add_error(current: &[u8], word: &str) -> EditError {
    with_word_added(Some(current), word).expect_err("refused")
}

#[test]
fn add_refuses_what_the_reader_would_skip() {
    assert_eq!(add_error(b"", "  "), EditError::Empty);
    assert_eq!(add_error(b"", "Zenn\nHono"), EditError::Control);
    assert_eq!(add_error(b"", "Hono\tRouter"), EditError::Control);
    assert_eq!(add_error(b"", "#Zenn"), EditError::Comment);
    assert_eq!(add_error(b"", "Z"), EditError::TooShort { min: 2 });
    assert_eq!(
        add_error(b"", &"a".repeat(65)),
        EditError::TooLong { max: 64 }
    );
    assert_eq!(add_error(b"", "ひみつ"), EditError::BadChars);
    assert_eq!(add_error(b"", "Hono  Router"), EditError::BadChars);
    assert_eq!(add_error(b"", "kara"), EditError::Particle);
}

#[test]
fn a_word_of_64_characters_is_accepted() {
    let word = "a".repeat(64);
    assert_eq!(entries(&added(Some(b""), &word)), [word]);
}

#[test]
fn add_refuses_a_duplicate_whatever_its_capitals() {
    assert_eq!(add_error(MIXED, "zenn"), EditError::Duplicate);
    assert_eq!(add_error(MIXED, "HONO ROUTER"), EditError::Duplicate);
    // A commented-out word is not an entry, so it can be added.
    assert_eq!(
        entries(&added(Some(MIXED), "Hono"))
            .last()
            .map(String::as_str),
        Some("Hono")
    );
}

fn numbered_words(count: usize) -> Vec<u8> {
    (0..count)
        .map(|index| format!("word{}\n", letters(index)))
        .collect::<String>()
        .into_bytes()
}

/// `index` in base 26 with the letters a–z, so every word is letters only.
fn letters(mut index: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'a' + u8::try_from(index % 26).expect("below 26"));
        index /= 26;
        if index == 0 {
            break;
        }
    }
    String::from_utf8(out).expect("ascii")
}

#[test]
fn add_refuses_a_word_past_the_entry_limit() {
    let full = numbered_words(MAX_ENTRIES);
    assert_eq!(parse(&full).expect("parse").len(), MAX_ENTRIES);
    assert_eq!(add_error(&full, "Zenn"), EditError::Full { max: 2000 });
    let one_short = numbered_words(MAX_ENTRIES - 1);
    assert_eq!(
        parse(&added(Some(&one_short), "Zenn"))
            .expect("parse")
            .len(),
        MAX_ENTRIES
    );
}

#[test]
fn add_refuses_to_grow_the_file_past_the_size_limit() {
    let mut big = vec![b'#'; MAX_FILE_BYTES - 5];
    big.push(b'\n');
    // MAX - 4 bytes: "Zen\n" reaches the limit exactly, "Zenn\n" goes one over.
    assert_eq!(added(Some(&big), "Zen").len(), MAX_FILE_BYTES);
    assert_eq!(
        add_error(&big, "Zenn"),
        EditError::WouldBeTooLarge {
            max_bytes: MAX_FILE_BYTES
        }
    );
}

#[test]
fn a_file_over_the_size_limit_is_not_edited() {
    let mut huge = vec![b'#'; MAX_FILE_BYTES];
    huge.push(b'\n');
    let too_large = EditError::TooLarge {
        max_bytes: MAX_FILE_BYTES,
    };
    assert_eq!(add_error(&huge, "Zenn"), too_large);
    assert_eq!(with_word_removed(&huge, "Zenn"), Err(too_large));
}

#[test]
fn add_to_a_crlf_file_appends_with_crlf() {
    let file = b"# c\r\nZenn\r\n";
    let bytes = added(Some(file), "Hono");
    assert_eq!(&bytes[..file.len()], file);
    assert_eq!(bytes, b"# c\r\nZenn\r\nHono\r\n".as_slice());
    // No final line ending: add the same one first.
    assert_eq!(
        added(Some(b"# c\r\nZenn"), "Hono"),
        b"# c\r\nZenn\r\nHono\r\n"
    );
    // The last ending present decides (here the file ends in a bare word).
    assert_eq!(
        added(Some(b"a\r\nb\nZenn"), "Hono"),
        b"a\r\nb\nZenn\nHono\n"
    );
    assert_eq!(
        added(Some(b"a\nb\r\nZenn"), "Hono"),
        b"a\nb\r\nZenn\r\nHono\r\n"
    );
}

// --- remove ------------------------------------------------------------------

#[test]
fn remove_drops_only_the_lines_of_that_entry() {
    let bytes = with_word_removed(MIXED, "Hono Router").expect("removed");
    assert_eq!(
        bytes,
        b"# header\n\nZenn\n# Hono\nde\n\xff\xfe bad\nHono.js\n"
    );
    let bytes = with_word_removed(MIXED, "Zenn").expect("removed");
    assert_eq!(
        bytes,
        b"# header\n\n# Hono\nde\nHono Router\r\n\xff\xfe bad\nHono.js\n"
    );
}

#[test]
fn remove_also_drops_a_later_duplicate_so_it_does_not_reappear() {
    let file = b"Zenn\nHono\n  zenn \nZENN";
    let bytes = with_word_removed(file, "Zenn").expect("removed");
    assert_eq!(bytes, b"Hono\n");
    assert_eq!(entries(&bytes), ["Hono"]);
}

#[test]
fn remove_from_a_crlf_file_keeps_the_other_lines_byte_for_byte() {
    let file = b"# c\r\nZenn\r\nHono\r\nzenn\r\nKibako\r\n";
    let bytes = with_word_removed(file, "Zenn").expect("removed");
    assert_eq!(bytes, b"# c\r\nHono\r\nKibako\r\n");
}

#[test]
fn remove_handles_a_last_line_without_newline() {
    assert_eq!(
        with_word_removed(b"Zenn\nHono", "Hono").expect("removed"),
        b"Zenn\n"
    );
}

#[test]
fn remove_keeps_a_byte_order_mark_on_the_first_line() {
    let file = "\u{feff}Zenn\nHono\n".as_bytes();
    assert_eq!(entries(file), ["Zenn", "Hono"]);
    let bytes = with_word_removed(file, "Zenn").expect("removed");
    assert_eq!(bytes, "\u{feff}Hono\n".as_bytes());
}

#[test]
fn remove_of_a_word_that_is_not_an_entry_is_not_found() {
    assert_eq!(with_word_removed(MIXED, "Kibako"), Err(EditError::NotFound));
    // Commented out or unusable lines are not entries.
    assert_eq!(with_word_removed(MIXED, "Hono"), Err(EditError::NotFound));
    assert_eq!(with_word_removed(MIXED, "de"), Err(EditError::NotFound));
}

// --- the list and the error kinds -------------------------------------------------

#[test]
fn the_list_has_the_entries_and_counts_unusable_lines() {
    let list = WordList::of(&parse(MIXED).expect("parse"), None);
    assert_eq!(list.entries, ["Zenn", "Hono Router", "Hono.js"]);
    // `de` and the line that is not UTF-8.
    assert_eq!(list.skipped, 2);
    assert_eq!(list.max_entries, 2000);
}

#[test]
fn errors_serialize_as_kinds_for_the_window() {
    let json = |error: EditError| serde_json::to_string(&error).expect("json");
    assert_eq!(json(EditError::Duplicate), r#"{"kind":"duplicate"}"#);
    assert_eq!(
        json(EditError::TooShort { min: 2 }),
        r#"{"kind":"too-short","min":2}"#
    );
    assert_eq!(
        json(EditError::WouldBeTooLarge { max_bytes: 262_144 }),
        r#"{"kind":"would-be-too-large","max_bytes":262144}"#
    );
    for error in [
        EditError::Full { max: 1 },
        EditError::NotFound,
        EditError::Symlink,
        EditError::TooLarge { max_bytes: 1 },
        EditError::UnsupportedFileSystem,
    ] {
        assert!(json(error).contains(error.as_str()), "{error:?}");
    }
}
