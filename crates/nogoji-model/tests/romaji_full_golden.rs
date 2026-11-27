//! 全文ローマ字の段階の、モデルを使わない部分を、Python の参照実装の記録（tests/fixtures/romaji_full_golden.json）と比べる。
//!
//! 記録は tools/export_romaji_full_golden.py が書き出す（例の文は eval/tests の入力と手書き。乱数の例は種を固定）。
//! 並びまで比べる（同点の選び方が Python の dict の順で決まるため）。費用は 1e-9 までの差を許す。
//! 偽のモデルで直す例・記録から作り直す例・節と名前の規則は tests/romaji_full_golden_fix.rs。

mod golden_full;

use golden_full::{
    assert_close, cases, chars, extra_words, flag, golden, index, number, spellings_named, table_of, text, with_extra,
};
use nogoji_model::romaji_full::guess::{dead_positions, guess_spans, head_spans, laugh_spans, SpanCosts};
use nogoji_model::romaji_full::kana::{romaji_edges, romaji_readings};
use nogoji_model::romaji_full::rules::{
    choose, clean_conversion, english_preserved, is_english_word, reading_matches, RunOption,
};
use nogoji_model::romaji_full::runs::{find_run_spans_and_respellings, has_glued_romaji_tail, sentence_dots};
use nogoji_model::romaji_full::segment::{looks_like_english_phrase, segment};
use nogoji_model::romaji_full::spacing::{
    absorbed_spaces, is_short_word_between_english, punctuation_after, punctuation_before,
};
use nogoji_model::romaji_full::table::{bundled_table, parse_table, EnglishTable};
use serde_json::{json, Value};

#[test]
fn bundled_table_matches_python() {
    let table = bundled_table();
    let ours: Vec<Value> = table.entries().map(|(k, v)| json!([k, v])).collect();
    assert_eq!(Value::Array(ours), golden()["table"]);
}

#[test]
fn table_rejects_malformed_lines() {
    assert!(parse_table("# c\n\ngithub\tGitHub\napi\tAPI\n").is_ok());
    for bad in [
        "github\tGitLab\n",
        "GitHub\tGitHub\n",
        "go\tGo\ngo\tgo\n",
        "a\tb\tc\n",
        "abc\n",
    ] {
        assert!(parse_table(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn romaji_edges_match_python() {
    for case in cases("edges") {
        let edges: Vec<Value> = romaji_edges(&chars(&case[0]), index(&case[1]))
            .into_iter()
            .map(|(end, kana)| json!([end, kana]))
            .collect();
        assert_eq!(Value::Array(edges), case[2], "{} @ {}", case[0], case[1]);
    }
}

#[test]
fn romaji_readings_match_python() {
    for case in cases("readings") {
        let readings: Vec<Value> = romaji_readings(&chars(&case[0])).into_iter().map(Value::from).collect();
        assert_eq!(Value::Array(readings), case[1], "{}", case[0]);
    }
}

#[test]
fn run_spans_and_sentence_dots_match_python() {
    for case in cases("runs") {
        let chars = chars(&case["text"]);
        let spellings = spellings_named(text(&case["spellings"]));
        let words = extra_words(&case["english"]);
        let (spans, respellings) = with_extra(&words, |english| {
            find_run_spans_and_respellings(&chars, &spellings, english)
        })
        .expect("並び");
        let context = format!("{} / {} / {}", case["text"], case["spellings"], case["english"]);
        let spans: Vec<Value> = spans.iter().map(|s| json!([s.start, s.end, s.kind.as_str()])).collect();
        assert_eq!(Value::Array(spans), case["runs"], "{context}");
        let respellings: Vec<Value> = respellings.iter().map(|(start, s)| json!([start, s])).collect();
        assert_eq!(Value::Array(respellings), case["respellings"], "{context}");
        let dots: Vec<usize> = sentence_dots(&chars).into_iter().collect();
        assert_eq!(json!(dots), case["dots"], "{context}");
    }
}

#[test]
fn glued_romaji_tails_match_python() {
    for case in cases("glued") {
        assert_eq!(
            Value::Bool(has_glued_romaji_tail(&chars(&case[0]))),
            case[1],
            "{}",
            case[0]
        );
    }
}

fn assert_span_costs(ours: &SpanCosts, theirs: &Value, context: &str) {
    let theirs = theirs.as_array().expect("配列");
    let spans: Vec<Value> = ours.iter().map(|((a, b), _)| json!([a, b])).collect();
    let expected: Vec<Value> = theirs.iter().map(|t| json!([t[0], t[1]])).collect();
    assert_eq!(spans, expected, "{context}");
    for (((_, _), cost), t) in ours.iter().zip(theirs) {
        assert_close(*cost, &t[2], context);
    }
}

#[test]
fn guesses_match_python() {
    for case in cases("guess") {
        let run = chars(&case["run"]);
        let context = text(&case["run"]);
        assert_eq!(json!(dead_positions(&run)), case["dead"], "{context}");
        assert_span_costs(&guess_spans(&run), &case["guess"], context);
        assert_span_costs(&head_spans(&run), &case["head"], context);
        assert_span_costs(&laugh_spans(&run), &case["laugh"], context);
    }
}

#[test]
fn segmentations_match_python() {
    for case in cases("segment") {
        let run = chars(&case["run"]);
        let table = table_of(&case["table"]);
        let words = extra_words(&case["extra"]);
        let fold_capital = flag(&case["fold_capital"]);
        let found = with_extra(&words, |extra| segment(&run, &table, extra, fold_capital)).expect("分けられる");
        let expected = case["result"].as_array().expect("配列");
        let context = format!(
            "{} / {} / {} / {fold_capital}",
            case["run"], case["table"], case["extra"]
        );
        let readings: Vec<String> = found.iter().map(|s| s.reading()).collect();
        let theirs: Vec<&str> = expected.iter().map(|s| text(&s["reading"])).collect();
        assert_eq!(readings, theirs, "{context}");
        for (seg, theirs) in found.iter().zip(expected) {
            assert_close(seg.cost, &theirs["cost"], &context);
            assert_eq!(json!(seg.converted_table_words), theirs["table"], "{context}");
            let pieces: Vec<Value> = seg
                .pieces
                .iter()
                .map(|p| json!([p.start, p.end, p.output, p.english, p.mark, p.name]))
                .collect();
            assert_eq!(Value::Array(pieces), theirs["pieces"], "{context}");
        }
    }
}

#[test]
fn english_phrases_match_python() {
    let segment_table = EnglishTable::from_pairs([
        ("github", "GitHub"),
        ("issue", "issue"),
        ("api", "API"),
        ("note", "note"),
        ("slack", "Slack"),
    ]);
    for case in cases("phrase") {
        // 4つ目があれば同梱の表（"@bundled"）、なければ分け方の試験の表
        let table = case.get(3).map_or_else(|| segment_table.clone(), table_of);
        let words = extra_words(&case[1]);
        let found = with_extra(&words, |extra| looks_like_english_phrase(text(&case[0]), &table, extra)).expect("判定");
        assert_eq!(Value::Bool(found), case[2], "{} / {}", case[0], case[1]);
    }
}

#[test]
fn spaces_and_punctuation_match_python() {
    for case in cases("absorb") {
        let (left, right) = absorbed_spaces(&chars(&case[0]), index(&case[1]), index(&case[2]), text(&case[3]));
        assert_eq!(
            json!([left, right]),
            case[4],
            "{} [{}, {}) {}",
            case[0],
            case[1],
            case[2],
            case[3]
        );
    }
    for case in cases("punct_after") {
        let found = punctuation_after(
            &chars(&case[0]),
            index(&case[1]),
            text(&case[2]),
            index(&case[3]),
            flag(&case[4]),
        );
        assert_eq!(found, text(&case[5]), "{case}");
    }
    for case in cases("punct_before") {
        let found = punctuation_before(&chars(&case[0]), index(&case[1]), text(&case[2]), index(&case[3]));
        assert_eq!(found, text(&case[4]), "{case}");
    }
}

#[test]
fn conversion_checks_match_python() {
    for case in cases("clean") {
        assert_eq!(
            clean_conversion(text(&case[0]), text(&case[1])).as_deref(),
            case[2].as_str(),
            "{case}"
        );
    }
    for case in cases("reading_matches") {
        assert_eq!(
            Value::Bool(reading_matches(text(&case[0]), text(&case[1]))),
            case[2],
            "{case}"
        );
    }
    for case in cases("english_preserved") {
        let words: Vec<&str> = case[1].as_array().expect("配列").iter().map(text).collect();
        assert_eq!(
            Value::Bool(english_preserved(text(&case[0]), &words)),
            case[2],
            "{case}"
        );
    }
}

#[test]
fn choose_matches_python() {
    for case in cases("choose") {
        let options: Vec<RunOption> = case[1]
            .as_array()
            .expect("配列")
            .iter()
            .map(|o| RunOption {
                text: text(&o[0]).to_string(),
                lm: number(&o[1]),
                converted_table_words: index(&o[2]),
                extra_penalty: number(&o[3]),
            })
            .collect();
        let (chosen, margin) = choose(number(&case[0]), &options, number(&case[2]));
        assert_eq!(json!([chosen.map(|o| o.text.as_str()), margin]), case[3], "{case}");
    }
}

#[test]
fn english_context_guard_matches_python() {
    let table = EnglishTable::from_pairs([("slack", "Slack"), ("zoom", "Zoom")]);
    let words = Some(["osaka", "zoom", "merge"].iter().map(|w| w.to_string()).collect());
    with_extra(&words, |extra| {
        for case in cases("short_word") {
            let english = |word: &str| is_english_word(word, &table, extra);
            let found = is_short_word_between_english(&chars(&case[0]), index(&case[1]), index(&case[2]), english)
                .expect("判定");
            assert_eq!(Value::Bool(found), case[3], "{case}");
        }
        for case in cases("english_word") {
            assert_eq!(
                Value::Bool(is_english_word(text(&case[0]), &table, extra).expect("判定")),
                case[1],
                "{case}"
            );
        }
    });
}
