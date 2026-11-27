//! 利用者の語の読み込みの試験（Python の eval/tests/test_user_words.py と同じ例。語はこの試験のために作ったもの）。

use super::*;

fn words_of(words: &UserWords) -> Vec<(&str, &str)> {
    words.entries().collect()
}

fn skip(line: usize, reason: SkipReason) -> SkippedLine {
    SkippedLine { line, reason }
}

#[test]
fn reads_plain_multi_word_and_symbol_entries() {
    let words = parse_user_words_text("Zenn\nHono\nHono Router\nHono.js\n");
    assert_eq!(
        words_of(&words),
        [
            ("zenn", "Zenn"),
            ("hono", "Hono"),
            ("hono router", "Hono Router"),
            ("hono.js", "Hono.js")
        ]
    );
    let kind = |kind| words.of_kind(kind).collect::<Vec<_>>();
    assert_eq!(kind(WordKind::Plain), [("zenn", "Zenn"), ("hono", "Hono")]);
    assert_eq!(kind(WordKind::MultiWord), [("hono router", "Hono Router")]);
    assert_eq!(kind(WordKind::Symbol), [("hono.js", "Hono.js")]);
    assert!(words.skipped().is_empty() && !words.is_empty() && words.len() == 4);
}

#[test]
fn ignores_comments_blank_lines_and_trims_whitespace() {
    let words = parse_user_words_text("# my words\n\n   \n  Zenn  \n\t#Hono\nkanata\r\n");
    assert_eq!(words_of(&words), [("zenn", "Zenn"), ("kanata", "kanata")]);
    assert!(words.skipped().is_empty());
    // Python の strip と同じ空白（U+3000・U+001C も除く）
    let words = parse_user_words_text("\u{3000}Zenn\u{1c}\n");
    assert_eq!(words_of(&words), [("zenn", "Zenn")]);
}

#[test]
fn strips_one_byte_order_mark() {
    assert_eq!(words_of(&parse_user_words_text("\u{feff}Zenn\n")), [("zenn", "Zenn")]);
    // 2つ目の BOM は語の一部（ASCII でない字）
    let twice = parse_user_words_text("\u{feff}\u{feff}Zenn\n");
    assert!(twice.is_empty());
    assert_eq!(twice.skipped(), [skip(1, SkipReason::BadChars)]);
}

#[test]
fn skips_invalid_lines_with_line_number_and_reason() {
    let long = "a".repeat(MAX_ENTRY_CHARS + 1);
    let cases: [(&str, SkipReason); 15] = [
        ("Hono  Router", SkipReason::BadChars),
        ("Hono\tRouter", SkipReason::BadChars),
        ("ほの", SkipReason::BadChars),
        ("naïve", SkipReason::BadChars),
        ("src/hono", SkipReason::BadChars),
        ("user_id", SkipReason::BadChars),
        ("Hono Router.js", SkipReason::BadChars),
        ("-hono", SkipReason::BadChars),
        ("hono.", SkipReason::BadChars),
        ("a..b", SkipReason::BadChars),
        ("123", SkipReason::BadChars),
        ("X", SkipReason::TooShort),
        ("de", SkipReason::Particle),
        ("Kara", SkipReason::Particle),
        (&long, SkipReason::TooLong),
    ];
    for (line, reason) in cases {
        let words = parse_user_words_text(&format!("Zenn\n# note\n{line}\nHono\n"));
        assert_eq!(words_of(&words), [("zenn", "Zenn"), ("hono", "Hono")], "{line}");
        assert_eq!(words.skipped(), [skip(3, reason)], "{line}");
    }
}

#[test]
fn particles_and_honorifics_are_refused() {
    for particle in ["no", "WO", "ha", "san", "Sama", "desu", "made", "e", "ka"] {
        let words = parse_user_words_text(particle);
        let reason = if particle.len() < MIN_ENTRY_CHARS {
            SkipReason::TooShort
        } else {
            SkipReason::Particle
        };
        assert_eq!(words.skipped(), [skip(1, reason)], "{particle}");
    }
}

#[test]
fn entry_of_exactly_the_limit_is_kept() {
    let entry = "a".repeat(MAX_ENTRY_CHARS);
    assert_eq!(parse_user_words_text(&entry).len(), 1);
}

#[test]
fn skipped_lines_and_debug_do_not_carry_the_text() {
    let words = parse_user_words_text("ひみつの語\nHimitsu\n");
    assert_eq!(words.skipped_count(), 1);
    let printed = format!("{words:?} {:?}", words.skipped());
    assert!(!printed.contains("ひみつ") && !printed.contains("Himitsu"), "{printed}");
}

#[test]
fn duplicate_keys_keep_the_first_entry() {
    let words = parse_user_words_text("Hono\nHONO\nhono\n");
    assert_eq!(words_of(&words), [("hono", "Hono")]);
    assert_eq!(
        words.skipped(),
        [skip(2, SkipReason::Duplicate), skip(3, SkipReason::Duplicate)]
    );
}

#[test]
fn a_bad_line_does_not_count_as_a_duplicate_key() {
    // 先に飛ばした行の鍵は、あとの正しい行を Duplicate にしない
    let words = parse_user_words_text("Hono!\nHono\n");
    assert_eq!(words_of(&words), [("hono", "Hono")]);
    assert_eq!(words.skipped(), [skip(1, SkipReason::BadChars)]);
}

#[test]
fn entries_over_the_limit_are_skipped_and_counted() {
    let lines: Vec<String> = (0..MAX_ENTRIES + 3)
        .map(|i| format!("word{}{i}x", char::from(b'a' + (i % 26) as u8)))
        .collect();
    let words = parse_user_word_lines(lines.iter().map(String::as_str));
    assert_eq!(words.len(), MAX_ENTRIES);
    assert_eq!(
        words.skipped(),
        [MAX_ENTRIES + 1, MAX_ENTRIES + 2, MAX_ENTRIES + 3].map(|line| skip(line, SkipReason::OverLimit))
    );
}

#[test]
fn recorded_skips_are_capped_but_all_are_counted() {
    let text = "?\n".repeat(MAX_RECORDED_SKIPS + 50);
    let words = parse_user_words_text(&text);
    assert_eq!(words.skipped().len(), MAX_RECORDED_SKIPS);
    assert_eq!(words.skipped_count(), MAX_RECORDED_SKIPS + 50);
    assert_eq!(words.skipped()[0], skip(1, SkipReason::TooShort));
}

#[test]
fn bytes_with_invalid_utf8_are_replaced() {
    let words = parse_user_words_bytes(b"Zenn\n\xff\xfeHono\nHono\n").expect("読める");
    assert_eq!(words_of(&words), [("zenn", "Zenn"), ("hono", "Hono")]);
    assert_eq!(words.skipped(), [skip(2, SkipReason::BadChars)]);
}

#[test]
fn files_over_the_size_limit_are_refused_without_their_content() {
    let big = vec![b'a'; MAX_FILE_BYTES + 1];
    let error = parse_user_words_bytes(&big).expect_err("大きすぎる");
    assert_eq!(
        error,
        UserWordsError::TooLarge {
            bytes: MAX_FILE_BYTES + 1
        }
    );
    assert!(!error.to_string().contains("aaa"));
    let exact = vec![b'#'; MAX_FILE_BYTES];
    assert!(parse_user_words_bytes(&exact).expect("上限ちょうどは読む").is_empty());
}

#[test]
fn lines_take_entries_like_eval_rows() {
    let words = parse_user_word_lines(["Zenn", "Hono Router", "bad entry!"]);
    assert_eq!(words_of(&words), [("zenn", "Zenn"), ("hono router", "Hono Router")]);
    assert_eq!(words.skipped(), [skip(3, SkipReason::BadChars)]);
    // 語の中の改行は空白でないので、語ごと飛ばす
    let words = parse_user_word_lines(["Zenn\nHono"]);
    assert!(words.is_empty());
    assert_eq!(words.skipped(), [skip(1, SkipReason::BadChars)]);
}

#[test]
fn line_numbers_count_lone_carriage_returns_as_part_of_a_line() {
    // "\r" だけでは行を分けない（Python の split("\n") と同じ）
    let words = parse_user_words_text("Zenn\rHono\nKibako\n");
    assert_eq!(words_of(&words), [("kibako", "Kibako")]);
    assert_eq!(words.skipped(), [skip(1, SkipReason::BadChars)]);
}

#[test]
fn symbol_names_follow_the_symbol_section_rules() {
    let words = parse_user_words_text("Vue3\nC++\nF#\nx.y-z\nhono-\n.hono\n");
    assert_eq!(
        words_of(&words),
        [
            ("vue3", "Vue3"),
            ("c++", "C++"),
            ("f#", "F#"),
            ("x.y-z", "x.y-z"),
            (".hono", ".hono")
        ]
    );
    assert_eq!(words.skipped(), [skip(5, SkipReason::BadChars)]);
}

#[test]
fn empty_input_gives_no_words() {
    for text in ["", "\n\n", "# nothing\n", "\u{feff}"] {
        let words = parse_user_words_text(text);
        assert!(words.is_empty() && words.skipped_count() == 0, "{text:?}");
    }
    assert_eq!(UserWords::default(), parse_user_words_text(""));
}

/// 種を固めた乱数（splitmix64）。依存を足さずに、ふぞろいな入力を作る。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

/// 壊れた入力でもパニックせず、決まりを守った結果を返す（ふぞろいな入力の試験）。
#[test]
fn random_bytes_never_panic_and_keep_the_invariants() {
    const PIECES: [&[u8]; 16] = [
        b"\n",
        b"\r",
        b"\r\n",
        b" ",
        b"\t",
        b"#",
        b"Hono",
        b"zenn",
        b".",
        b"-",
        b"\xff",
        b"\xe3\x81",
        "あ".as_bytes(),
        "\u{feff}".as_bytes(),
        b"de",
        b"\x00",
    ];
    let mut random = Random(20_261_125);
    for round in 0..3000 {
        let mut bytes = Vec::new();
        let pieces = random.below(80);
        for _ in 0..pieces {
            if random.below(3) == 0 {
                bytes.push(u8::try_from(random.below(256)).unwrap_or(0));
            } else {
                bytes.extend_from_slice(PIECES[random.below(PIECES.len())]);
            }
        }
        if round % 500 == 0 {
            bytes.extend(std::iter::repeat(b'a').take(MAX_FILE_BYTES));
        }
        let Ok(words) = parse_user_words_bytes(&bytes) else {
            assert!(bytes.len() > MAX_FILE_BYTES);
            continue;
        };
        assert!(words.len() <= MAX_ENTRIES);
        assert!(words.skipped().len() <= MAX_RECORDED_SKIPS && words.skipped().len() <= words.skipped_count());
        let mut keys = HashSet::new();
        for (key, spelling) in words.entries() {
            assert!(keys.insert(key.to_string()), "鍵が重なった");
            assert_eq!(spelling.to_ascii_lowercase(), key);
            let length = spelling.chars().count();
            assert!((MIN_ENTRY_CHARS..=MAX_ENTRY_CHARS).contains(&length) && spelling.is_ascii());
        }
        let lines = String::from_utf8_lossy(&bytes).split('\n').count();
        assert!(words.skipped().iter().all(|s| (1..=lines).contains(&s.line)));
    }
}
