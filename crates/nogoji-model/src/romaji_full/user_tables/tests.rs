//! 利用者の語を全文ローマ字の段階に当てる試験（Python の eval/tests/test_romaji_full_user_words.py と同じ例。
//! 例文と語はその試験のために作ったもの）。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;

use super::*;
use crate::error::ModelError;
use crate::romaji_full::chars::to_chars;
use crate::romaji_full::fixer::FullFixer;
use crate::romaji_full::materialize::materialize;
use crate::romaji_full::runs::find_run_spans_and_respellings_with;
use crate::romaji_full::segment::{segment, segment_forced, Segmentation};
use crate::romaji_full::table::bundled_table;
use crate::romaji_full::user_words::parse_user_words_text;
use crate::stage1::KanaKanjiModel;
use crate::zenz_text::{INPUT_TAG, OUTPUT_TAG};

fn table() -> &'static EnglishTable {
    bundled_table()
}

fn names(pairs: &[(&str, &str)]) -> UserNameIndex {
    UserNameIndex::new(pairs.iter().copied())
}

/// (並びの文字列, 表記 {位置: 表記})。
fn runs_and_respell(text: &str, user: Option<&UserNameIndex>) -> (Vec<String>, BTreeMap<usize, String>) {
    let chars = to_chars(text);
    let (spans, respell) = find_run_spans_and_respellings_with(&chars, &table().spellings(), None, user).expect("並び");
    let runs = spans.iter().map(|s| to_string(&chars[s.start..s.end])).collect();
    (runs, respell)
}

fn expect(runs: &[&str], respell: &[(usize, &str)]) -> (Vec<String>, BTreeMap<usize, String>) {
    (
        runs.iter().map(|r| r.to_string()).collect(),
        respell.iter().map(|(p, s)| (*p, s.to_string())).collect(),
    )
}

// --- 並びの見つけ方 ------------------------------------------------------------------------------

#[test]
fn user_word_with_glued_particle_tail_stays_outside_the_run() {
    let zenn = names(&[("zenn", "Zenn")]);
    assert_eq!(
        runs_and_respell("zennnokiji wo kaita", Some(&zenn)),
        expect(&["nokiji wo kaita"], &[(4, "Zenn")])
    );
}

#[test]
fn user_word_inside_an_ordinary_word_is_not_applied() {
    let hono = names(&[("hono", "Hono")]);
    let plain = runs_and_respell("honokana kaori", None);
    assert_eq!(runs_and_respell("honokana kaori", Some(&hono)), plain);
    assert_eq!(plain, expect(&["honokana kaori"], &[]));
    assert_eq!(
        runs_and_respell("honoo ga moeru", Some(&hono)),
        expect(&["honoo ga moeru"], &[])
    );
}

#[test]
fn user_word_split_reuses_the_symbol_name_tail_tests() {
    let hono = names(&[("hono", "Hono")]);
    let check = |text, runs: &[&str], respell: &[(usize, &str)]| {
        assert_eq!(runs_and_respell(text, Some(&hono)), expect(runs, respell), "{text}");
    };
    check("honowotsukau", &["wotsukau"], &[(4, "Hono")]);
    check("honode atarashii apuri", &["de atarashii apuri"], &[(4, "Hono")]);
    check("tsukatta no ha honodesu", &["tsukatta no ha", "desu"], &[(19, "Hono")]);
    check("honodeta", &["honodeta"], &[]);
    check("honodenote", &["honodenote"], &[]);
    check("honode is fast", &["honode is fast"], &[]);
}

#[test]
fn user_word_typed_in_another_case_is_respelled() {
    let hono = names(&[("hono", "Hono")]);
    assert_eq!(
        runs_and_respell("Honode tsukau", Some(&hono)),
        expect(&["de tsukau"], &[])
    );
    assert_eq!(
        runs_and_respell("HONOde tsukau", Some(&hono)),
        expect(&["de tsukau"], &[(4, "Hono")])
    );
    let kanata = names(&[("kanata", "kanata")]);
    assert_eq!(
        runs_and_respell("kanatanokiji wo yomu", Some(&kanata)),
        expect(&["nokiji wo yomu"], &[])
    );
}

#[test]
fn user_symbol_name_splits_like_the_bundled_symbol_names() {
    let tama = names(&[("tama.js", "Tama.js")]);
    assert_eq!(
        runs_and_respell("tama.jsde tsukutta", Some(&tama)),
        expect(&["de tsukutta"], &[(7, "Tama.js")])
    );
    assert_eq!(
        runs_and_respell("Tama.jsnosettei wo kaeru", Some(&tama)),
        expect(&["nosettei wo kaeru"], &[])
    );
    // 続きがなければ語ごと対象外（名前の中をほかの規則で切らない）
    assert_eq!(
        runs_and_respell("tama.jsx wo yomu", Some(&tama)),
        expect(&["wo yomu"], &[])
    );
}

#[test]
fn user_words_are_not_applied_in_urls_paths_or_code() {
    let hono = names(&[("hono", "Hono")]);
    assert!(runs_and_respell("https://example.com/honode", Some(&hono)).1.is_empty());
    assert_eq!(runs_and_respell("src/honodetsukau", Some(&hono)), expect(&[], &[]));
    assert_eq!(
        runs_and_respell("`honowotsukau` wo yomu", Some(&hono)),
        expect(&["wo yomu"], &[])
    );
}

#[test]
fn user_words_override_bundled_symbol_names() {
    let next = names(&[("next.js", "NEXT.js")]);
    assert_eq!(
        runs_and_respell("next.jsde tsukutta", Some(&next)),
        expect(&["de tsukutta"], &[(7, "NEXT.js")])
    );
}

#[test]
fn no_user_words_is_the_same_as_before() {
    let empty = UserNameIndex::default();
    for text in [
        "zennnokiji wo kaita",
        "next.jsde tsukutta",
        "NextAuthwotsukau",
        "honokana kaori",
    ] {
        assert_eq!(
            runs_and_respell(text, Some(&empty)),
            runs_and_respell(text, None),
            "{text}"
        );
    }
}

#[test]
fn short_plain_user_words_do_not_split_ordinary_words() {
    for (text, word) in [
        ("hitotoshite ikiru", "Hi"),
        ("kinoushita", "Ki"),
        ("mitodoketa hanashi", "Mi"),
        ("gonokoto", "Go"),
    ] {
        let key = word.to_ascii_lowercase();
        let index = names(&[(key.as_str(), word)]);
        assert_eq!(
            runs_and_respell(text, Some(&index)),
            runs_and_respell(text, None),
            "{text}"
        );
    }
}

#[test]
fn odd_tokens_never_panic() {
    let index = names(&[("hono", "Hono"), ("tama.js", "Tama.js"), ("c++", "C++")]);
    for text in [
        "",
        "h",
        "hono",
        "HONO",
        "honoあ",
        "tama.js",
        "c++",
        "ｈｏｎｏde",
        "İhonode",
        "hono_de",
        "c++kara",
    ] {
        let _ = runs_and_respell(text, Some(&index));
    }
}

// --- 分け方 --------------------------------------------------------------------------------------

fn forced(pairs: &[(&str, &str)]) -> EnglishTable {
    EnglishTable::from_pairs(pairs.iter().copied())
}

fn english_words_of(segs: &[Segmentation]) -> Vec<Vec<String>> {
    segs.iter()
        .map(|s| s.english_words().into_iter().map(str::to_string).collect())
        .collect()
}

fn segs(run: &str, forced_words: Option<&EnglishTable>, fold_capital: bool) -> Vec<Segmentation> {
    segment_forced(&to_chars(run), table(), None, fold_capital, forced_words).expect("分け方")
}

#[test]
fn whole_word_user_word_is_forced_in_every_segmentation() {
    let found = segs("kyou ha hono de tsukuru", Some(&forced(&[("hono", "Hono")])), true);
    assert!(!found.is_empty());
    assert!(english_words_of(&found).iter().all(|w| w.contains(&"Hono".to_string())));
    assert!(found.iter().all(|s| !s.reading().contains("ホノ")));
}

#[test]
fn forced_user_word_overrides_the_table_spelling_and_matches_any_case() {
    let found = segs("zenn ni kaita", Some(&forced(&[("zenn", "ZENN")])), true);
    assert!(!found.is_empty() && english_words_of(&found).iter().all(|w| w == &["ZENN"]));
    let found = segs("Hono de tsukuru", Some(&forced(&[("hono", "Hono")])), false);
    assert!(!found.is_empty() && english_words_of(&found).iter().all(|w| w[0] == "Hono"));
}

#[test]
fn forced_multi_word_user_name_keeps_all_words_and_the_space() {
    let words = forced(&[("hono", "Hono"), ("hono router", "Hono Router")]);
    let found = segs("hono router de tsukau", Some(&words), true);
    assert!(!found.is_empty());
    for seg in &found {
        assert_eq!(seg.english_words(), ["Hono", "Router"]);
        assert!(seg.reading().starts_with("HonoRouter"));
        assert_eq!(
            seg.restore_marks("HonoRouterで使う").as_deref(),
            Some("Hono Routerで使う")
        );
    }
}

#[test]
fn forced_user_word_is_not_lowercased_in_command_form() {
    let found = segs("git rebase wo shita", Some(&forced(&[("git", "GIT")])), true);
    assert!(!found.is_empty() && english_words_of(&found).iter().all(|w| w[0] == "GIT"));
}

#[test]
fn user_word_inside_a_longer_word_is_not_forced() {
    let run = to_chars("honokana kaori");
    let before = segment(&run, table(), None, true).expect("分け方");
    assert_eq!(segs("honokana kaori", Some(&forced(&[("hono", "Hono")])), true), before);
}

#[test]
fn no_forced_words_is_the_same_as_before() {
    let empty = EnglishTable::default();
    for run in [
        "kyou ha hono de tsukuru",
        "google drive ni oite",
        "git rebase main",
        "zenn ni kaita",
    ] {
        let before = segment(&to_chars(run), table(), None, true).expect("分け方");
        assert_eq!(segs(run, Some(&empty), true), before, "{run}");
        assert_eq!(segs(run, None, true), before, "{run}");
    }
}

#[test]
fn short_plain_user_word_is_still_forced_as_a_whole_word() {
    let found = segs("kyou ha go de kaku", Some(&forced(&[("go", "Go")])), true);
    assert!(!found.is_empty() && english_words_of(&found).iter().all(|w| w.contains(&"Go".to_string())));
}

// --- 表 ------------------------------------------------------------------------------------------

#[test]
fn tables_split_the_words_by_kind_and_override_the_base() {
    let words = parse_user_words_text("Github\nZenn\nHono Router\nTama.js\n");
    let base = EnglishTable::from_pairs([("github", "GitHub"), ("slack", "Slack")]);
    let tables = UserWordTables::new(&words, &base);
    assert_eq!(tables.len(), 4);
    // 分け方の表は、表にある鍵だけ利用者の表記にする（表にない zenn は足さない）
    let segment_table = tables.segment_table(&base);
    assert_eq!(
        segment_table.entries().collect::<Vec<_>>(),
        [("github", "Github"), ("slack", "Slack")]
    );
    let spellings = tables.spellings(&base);
    assert!(spellings.contains("GitHub") && spellings.contains("Github") && !spellings.contains("Zenn"));
    assert_eq!(
        tables.forced().map(|t| t.entries().collect::<Vec<_>>()),
        Some(vec![
            ("github", "Github"),
            ("zenn", "Zenn"),
            ("hono router", "Hono Router")
        ])
    );
    assert!(tables.phrase_table(&base).contains("zenn") && tables.phrase_table(&base).contains("slack"));
    assert!(tables.phrase_names().contains("hono router") && tables.phrase_names().contains("google drive"));
    assert!(tables.symbol_names().contains("tama.js") && tables.symbol_names().contains("next.js"));
    assert_eq!(tables.user_keys().iter().collect::<Vec<_>>(), ["github", "zenn"]);
    let index = tables.run_names().expect("並びの名前");
    assert!(index.starts_with_symbol_name(&to_chars("TAMA.jsde")) && !index.starts_with_symbol_name(&to_chars("zenn")));
}

#[test]
fn empty_words_give_the_same_tables_as_before() {
    let tables = UserWordTables::new(&UserWords::default(), table());
    assert!(tables.is_empty() && tables.run_names().is_none() && tables.forced().is_none());
    assert_eq!(tables.spellings(table()), table().spellings());
    assert!(std::ptr::eq(tables.segment_table(table()), table()));
}

// --- 直す ----------------------------------------------------------------------------------------

/// 読みを決まった表記に変える。採点は、英字1字につき −3、それ以外の字につき −1（Python の試験の FakeModel）。
struct FakeModel(HashMap<&'static str, &'static str>);

impl FakeModel {
    fn new() -> Self {
        Self(HashMap::from([
            ("ノキジヲカイタ", "の記事を書いた"),
            ("ホノカナカオリ", "ほのかな香り"),
            ("キョウハHonoデツクル", "今日はHonoで作る"),
            ("キョウハホノデツクル", "今日はほので作る"),
            ("デツクル", "で作る"),
            ("キノウ", "昨日"),
            ("デツクッタ", "で作った"),
        ]))
    }
}

impl KanaKanjiModel for FakeModel {
    fn score_outputs(&mut self, _prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        let weight = |ch: char| if ch.is_ascii_alphabetic() { 3.0 } else { 1.0 };
        Ok(outputs.iter().map(|o| -o.chars().map(weight).sum::<f64>()).collect())
    }

    fn beam(&mut self, _prompt: &str, _width: usize, _max: usize) -> Result<Vec<(String, f64)>, ModelError> {
        Ok(Vec::new())
    }

    fn greedy(&mut self, prompt: &str, _max: usize, _cancel: &AtomicBool) -> Result<Option<String>, ModelError> {
        let reading = prompt
            .split(INPUT_TAG)
            .nth(1)
            .unwrap_or_default()
            .trim_end_matches(OUTPUT_TAG);
        Ok(Some(
            self.0
                .get(reading)
                .map_or_else(|| reading.to_string(), |s| s.to_string()),
        ))
    }
}

/// 空の表（Python の試験の `table={}`）で直す。
fn fix(text: &str, words: Option<&str>) -> crate::romaji_full::RomajiFullOutput {
    fix_with_table(text, words, &EnglishTable::default())
}

fn fix_with_table(text: &str, words: Option<&str>, base: &EnglishTable) -> crate::romaji_full::RomajiFullOutput {
    let tables = words.map(|w| UserWordTables::new(&parse_user_words_text(w), base));
    let mut model = FakeModel::new();
    let cancel = AtomicBool::new(false);
    let fixer = FullFixer::new(&mut model, base, None, None, &cancel);
    let mut fixer = match &tables {
        Some(tables) => fixer.with_user_words(tables),
        None => fixer,
    };
    fixer.fix(text, 4.0).expect("直せる")
}

#[test]
fn fix_keeps_the_glued_user_word_and_converts_the_tail() {
    let output = fix("zennnokiji wo kaita", Some("Zenn\n"));
    assert_eq!(output.text, "Zennの記事を書いた");
    assert_eq!(output.records[0].respell.as_deref(), Some("Zenn"));
    assert_eq!(
        materialize("zennnokiji wo kaita", &output.records, 4.0).expect("作り直し"),
        output.text
    );
    // 段階2 から守る範囲は、表記にした名前を含む
    assert_eq!(output.output_windows(), [nogoji_core::Span::new(0, 11)]);
}

#[test]
fn fix_applies_whole_words_but_not_parts_of_words() {
    assert_eq!(fix("honokana kaori", Some("Hono\n")).text, "ほのかな香り");
    let output = fix("kyou ha hono de tsukuru", Some("Hono\n"));
    assert_eq!(output.text, "今日はHonoで作る");
    assert!(output.records[0].options.iter().all(|o| o.text.contains("Hono")));
    assert_eq!(fix("kyou ha hono de tsukuru", None).text, "今日はほので作る");
    assert_eq!(fix("kyou ha hono de tsukuru", Some("")).text, "今日はほので作る");
}

#[test]
fn fix_keeps_sentences_with_user_words_that_must_not_change() {
    let base = EnglishTable::from_pairs([("npm", "npm"), ("install", "install")]);
    for text in ["honoを入れた。", "https://hono.dev/docs を見て", "npm install hono"] {
        assert_eq!(fix_with_table(text, Some("Hono\n"), &base).text, text);
    }
}

#[test]
fn fix_removes_the_space_before_a_user_symbol_name_like_a_bundled_one() {
    assert_eq!(
        fix("kinou tama.jsde tsukutta", Some("Tama.js\n")).text,
        "昨日Tama.jsで作った"
    );
}

#[test]
fn user_word_counts_as_english_for_the_english_line_guard() {
    let base = EnglishTable::default();
    let tables = UserWordTables::new(&parse_user_words_text("Hono"), &base);
    let mut model = FakeModel::new();
    let cancel = AtomicBool::new(false);
    let fixer = FullFixer::new(&mut model, &base, None, None, &cancel);
    let english = |fixer: &FullFixer<FakeModel>| {
        crate::romaji_full::rules::is_english_word_with("hono", &base, fixer.user_keys(), None).expect("判定")
    };
    assert!(!english(&fixer));
    let fixer = fixer.with_user_words(&tables);
    assert!(english(&fixer));
}

// --- 英語の文か ----------------------------------------------------------------------------------

#[test]
fn user_words_count_as_table_words_and_names_in_the_phrase_check() {
    use crate::romaji_full::phrase::looks_like_english_phrase_with;
    let base = EnglishTable::default();
    let tables = UserWordTables::new(&parse_user_words_text("Zenn\nKibako\nHono Router\n"), &base);
    let phrase = |run: &str, tables: &UserWordTables| {
        looks_like_english_phrase_with(run, tables.phrase_table(&base), None, tables.phrase_names()).expect("判定")
    };
    let none = UserWordTables::default();
    // 表の語と同じ: すべての語が英語の規則に入る
    assert!(phrase("the zenn kibako", &tables) && !phrase("the zenn kibako", &none));
    // 2語以上の名前は英単語の1語
    assert!(phrase("i use hono router", &tables) && !phrase("i use hono router", &none));
    // 名前と助詞だけの並びは英語の文でない
    assert!(!phrase("hono router de tsukau", &tables));
}

/// 語の表を通った語（記号を含む名前・2語以上の名前・短い語）と、ふぞろいな文を組み合わせても、段階はパニックせず
/// 文を返す（ふぞろいな入力の試験。乱数は種を固めた splitmix64）。
#[test]
fn random_texts_with_odd_user_words_never_panic() {
    const WORDS: &str = "Zenn\nHono\nHono Router\nc++\nC#\na.b-c\n.hono\nVue3\nGo\nX1\nab cd ef\nzz\n";
    const PIECES: [&str; 24] = [
        "zenn", "hono", "router", "c++", "c#", "a.b-c", ".hono", "vue3", "go", "x1", "ab", "cd", "no", "de", "wo",
        "desu", "kara", " ", " ", "  ", "。", "Zenn", "HONO", "ka",
    ];
    let mut state: u64 = 20_261_126;
    let mut next = |limit: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % limit as u64) as usize
    };
    let base = table();
    let tables = UserWordTables::new(&parse_user_words_text(WORDS), base);
    assert!(tables.len() >= 10);
    for _ in 0..300 {
        let text: String = (0..1 + next(8)).map(|_| PIECES[next(PIECES.len())]).collect();
        let mut model = FakeModel::new();
        let cancel = AtomicBool::new(false);
        let mut fixer = FullFixer::new(&mut model, base, None, None, &cancel).with_user_words(&tables);
        let output = fixer.fix(&text, 4.0).expect("直せる");
        assert!(!output.text.is_empty() || text.is_empty());
    }
}

/// 記号の名前が上限いっぱい（2000 語）でも、約 5000 字の文の並び探しと空白の判断が遅くならない（ゆるい上限）。
#[test]
fn many_symbol_names_stay_fast() {
    use crate::romaji_full::spacing::absorbed_spaces_with;
    use crate::romaji_full::user_words::MAX_ENTRIES;
    use std::time::{Duration, Instant};
    let lines: String = (0..MAX_ENTRIES).map(|i| format!("W{i}.js\n")).collect();
    let tables = UserWordTables::new(&parse_user_words_text(&lines), table());
    assert_eq!(tables.len(), MAX_ENTRIES);
    let mut text = String::new();
    while text.chars().count() < 5000 {
        text.push_str("kinou w1999.jsde tsukutta. kore ha W7.js no settei de, x.jsde ugoku ");
    }
    let chars = to_chars(&text);
    let spellings = tables.spellings(table());
    let started = Instant::now();
    let (spans, respell) =
        find_run_spans_and_respellings_with(&chars, &spellings, None, tables.run_names()).expect("並び");
    let mut absorbed = 0;
    for span in &spans {
        let (left, right) = absorbed_spaces_with(&chars, span.start, span.end, "で", tables.symbol_names());
        absorbed += left + right;
    }
    let elapsed = started.elapsed();
    eprintln!(
        "記号の名前 {MAX_ENTRIES} 語・{} 字: 並び {} / 表記 {} / 消す空白 {absorbed} / {elapsed:?}",
        chars.len(),
        spans.len(),
        respell.len()
    );
    assert!(!respell.is_empty() && absorbed > 0);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}
