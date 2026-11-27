//! 段階1（zenz の再変換チェック）の、文字列だけを扱う部品。Python の `zenz_text` と同じ結果を出す。
//!
//! 位置と長さは、すべて文字（Unicode スカラー値）の数。Python の `str` の添字と同じ。

use nogoji_core::difflib::{opcodes, Tag};
use nogoji_core::{has_kanji, is_kanji, Span};

// zenz-v3 系の入力形式（AzooKeyKanaKanjiConverter の ZenzPromptBuilder.swift）
pub const INPUT_TAG: char = '\u{ee00}';
pub const OUTPUT_TAG: char = '\u{ee01}';
pub const LEFT_CONTEXT_TAG: char = '\u{ee02}';
/// 右文脈は v3.2 から
pub const RIGHT_CONTEXT_TAG: char = '\u{ee07}';
/// Zenzai の既定値（ZenzPromptBuilder の maxLength ?? 40）
pub const MAX_CONTEXT_CHARS: usize = 40;

const HIRAGANA_RANGE: (char, char) = ('ぁ', 'ゖ');
const KATAKANA_RANGE: (char, char) = ('ァ', 'ヶ');
const HIRAGANA_TO_KATAKANA_OFFSET: u32 = 0x60;
const LONG_VOWEL_MARK: char = 'ー';
/// かなの繰り返し記号（平仮名の範囲 ぁ〜ゖ、片仮名の範囲 ァ〜ヶ の外にある）
const KANA_ITERATION_MARKS: [char; 4] = ['ゝ', 'ゞ', 'ヽ', 'ヾ'];
const SENTENCE_END_CHARS: &str = "。！？!?\n";
const HALF_WIDTH_SPACE: char = ' ';
const FULL_WIDTH_SPACE: char = '\u{3000}';

/// 英字（半角・全角）。日本語に直接くっついた、小文字だけの英字の並びは、ローマ字入力の打ち間違いの跡とみなす
const LATIN_RANGES: [(char, char); 4] = [('A', 'Z'), ('a', 'z'), ('Ａ', 'Ｚ'), ('ａ', 'ｚ')];
/// 大文字を1つでも含む英字の並びは、跡とみなさない（A案・Excel表など、正しい書き方）
const UPPERCASE_LATIN_RANGES: [(char, char); 2] = [('A', 'Z'), ('Ａ', 'Ｚ')];

pub fn is_hiragana(ch: char) -> bool {
    HIRAGANA_RANGE.0 <= ch && ch <= HIRAGANA_RANGE.1
}

pub fn is_katakana(ch: char) -> bool {
    (KATAKANA_RANGE.0 <= ch && ch <= KATAKANA_RANGE.1) || ch == LONG_VOWEL_MARK
}

/// かな・漢字（長音記号と、かなの繰り返し記号 ゝゞヽヾ を含む）か。「々」は漢字として含まれる。Python の `is_japanese` と同じ。
///
/// 結合文字の濁点・半濁点（U+3099・U+309A）は含めない（英字でもないので、英字の並びを切るだけ）。
pub fn is_japanese(ch: char) -> bool {
    is_kanji(ch) || is_hiragana(ch) || is_katakana(ch) || KANA_ITERATION_MARKS.contains(&ch)
}

pub fn is_latin(ch: char) -> bool {
    LATIN_RANGES.iter().any(|&(low, high)| low <= ch && ch <= high)
}

pub fn is_uppercase_latin(ch: char) -> bool {
    UPPERCASE_LATIN_RANGES
        .iter()
        .any(|&(low, high)| low <= ch && ch <= high)
}

/// 日本語の文字に直接くっついている、小文字だけの英字の並びの範囲（打ち間違いの跡。例: 「小さいk道」の k）。
/// Python の `stray_latin_spans` と同じ。
///
/// 英字の並びの直前か直後が、かな・漢字ならくっついているとみなす。空白・記号・数字・文の端をはさめば対象外。
/// ローマ字入力の打ち間違いで残る英字は小文字なので、大文字を1つでも含む並び（A案・Excel表・iPhoneで）は、
/// 正しい書き方とみなして対象外にする。
pub fn stray_latin_spans(chars: &[char]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if !is_latin(chars[position]) {
            position += 1;
            continue;
        }
        let end = (position..chars.len())
            .find(|&i| !is_latin(chars[i]))
            .unwrap_or(chars.len());
        let before = position > 0 && is_japanese(chars[position - 1]);
        let after = end < chars.len() && is_japanese(chars[end]);
        let lowercase_only = !chars[position..end].iter().copied().any(is_uppercase_latin);
        if lowercase_only && (before || after) {
            spans.push(Span::new(position, end));
        }
        position = end;
    }
    spans
}

/// `span` が `others` のどれかと重なるか、隣り合っているか。
pub fn touches_any(span: Span, others: &[Span]) -> bool {
    others
        .iter()
        .any(|other| span.start <= other.end && other.start <= span.end)
}

/// 漢字を1字以上含み、漢字と平仮名だけでできているか（例: 追い返さ、以外）。
pub fn is_kanji_word(text: &str) -> bool {
    has_kanji(text) && text.chars().all(|ch| is_kanji(ch) || is_hiragana(ch))
}

/// 読みとして使える文字列か（片仮名と長音記号だけ）。
pub fn is_katakana_reading(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_katakana)
}

/// 平仮名を片仮名にする。それ以外の文字はそのまま。
pub fn to_katakana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if is_hiragana(ch) {
                char::from_u32(u32::from(ch) + HIRAGANA_TO_KATAKANA_OFFSET).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// `before` と `after` の違いを (before 側, after 側) の組で返す。
///
/// 共通の先頭と末尾を先に外す（送り仮名が同じ字の並びでも、違いが割れないようにする）。
pub fn changed_segments(before: &str, after: &str) -> Vec<(String, String)> {
    let before: Vec<char> = before.chars().collect();
    let after: Vec<char> = after.chars().collect();
    let limit = before.len().min(after.len());
    let head = (0..limit).take_while(|&i| before[i] == after[i]).count();
    let tail = (0..limit - head)
        .take_while(|&i| before[before.len() - 1 - i] == after[after.len() - 1 - i])
        .count();
    let core_before = &before[head..before.len() - tail];
    let core_after = &after[head..after.len() - tail];
    opcodes(core_before, core_after)
        .into_iter()
        .filter(|op| op.tag != Tag::Equal)
        .map(|op| {
            (
                core_before[op.i1..op.i2].iter().collect(),
                core_after[op.j1..op.j2].iter().collect(),
            )
        })
        .collect()
}

/// `original` を `alternative` に置き換えるのが「漢字語どうしの入れ替え」か。
///
/// どちらも漢字語で、違っている箇所のすべてで両側に漢字がある（漢字と仮名の入れ替えは通さない）。
pub fn is_kanji_swap(original: &str, alternative: &str) -> bool {
    if original == alternative || !(is_kanji_word(original) && is_kanji_word(alternative)) {
        return false;
    }
    changed_segments(original, alternative)
        .iter()
        .all(|(before, after)| has_kanji(before) && has_kanji(after))
}

/// `position` を含む文の範囲。文は「。！？!?」と改行で区切る（区切り文字は文の末尾に含める）。
/// `position` が範囲外なら `None`。
pub fn sentence_span(chars: &[char], position: usize) -> Option<Span> {
    if position >= chars.len() {
        return None;
    }
    let is_end = |ch: char| SENTENCE_END_CHARS.contains(ch);
    let start = (0..position).rev().find(|&i| is_end(chars[i])).map_or(0, |i| i + 1);
    let end = (position..chars.len())
        .find(|&i| is_end(chars[i]))
        .unwrap_or(chars.len());
    Some(Span::new(start, (end + 1).min(chars.len())))
}

/// Zenzai の preprocessText と同じ。半角空白は全角空白に、改行は取り除く。
pub fn normalize_for_model(text: &str) -> String {
    text.chars()
        .filter(|&ch| ch != '\n')
        .map(|ch| if ch == HALF_WIDTH_SPACE { FULL_WIDTH_SPACE } else { ch })
        .collect()
}

fn last_chars(text: &str, count: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(count)..].iter().collect()
}

/// zenz-v3.2 の変換用プロンプト。左文脈は末尾、右文脈は先頭から `MAX_CONTEXT_CHARS` 文字だけ使う。
///
/// 形式: `[\u{EE02} 左文脈][\u{EE07} 右文脈]\u{EE00} 読み \u{EE01}`。読みが空なら `None`。
pub fn build_prompt(left: &str, right: &str, reading: &str) -> Option<String> {
    if reading.is_empty() {
        return None;
    }
    let left_part = last_chars(&normalize_for_model(left), MAX_CONTEXT_CHARS);
    let right_part: String = normalize_for_model(right).chars().take(MAX_CONTEXT_CHARS).collect();
    let mut prompt = String::new();
    if !left_part.is_empty() {
        prompt.push(LEFT_CONTEXT_TAG);
        prompt.push_str(&left_part);
    }
    if !right_part.is_empty() {
        prompt.push(RIGHT_CONTEXT_TAG);
        prompt.push_str(&right_part);
    }
    prompt.push(INPUT_TAG);
    prompt.push_str(&normalize_for_model(reading));
    prompt.push(OUTPUT_TAG);
    Some(prompt)
}

/// モデルが挙げた候補から、漢字語どうしの入れ替えになるもののうち最も確率の高いものを選ぶ。
///
/// 返すのは (候補, 余裕)。余裕 = 候補の対数確率 − 元の表記の対数確率。同点なら先に出てきたほう（Python の `max` と同じ）。
pub fn best_swap(original: &str, original_logprob: f64, hypotheses: &[(String, f64)]) -> Option<(String, f64)> {
    let mut best: Option<&(String, f64)> = None;
    for hypothesis in hypotheses.iter().filter(|(text, _)| is_kanji_swap(original, text)) {
        if best.map_or(true, |(_, score)| hypothesis.1 > *score) {
            best = Some(hypothesis);
        }
    }
    best.map(|(text, score)| (text.clone(), score - original_logprob))
}

/// ビーム探索を打ち切ってよいか。続きのある候補の最良が、出力し終えた候補の width 番目を下回ったら止める。
pub fn beam_should_stop(live: &[f64], finished: &[f64], width: usize) -> bool {
    if live.is_empty() {
        return true;
    }
    if width == 0 || finished.len() < width {
        return false;
    }
    let mut sorted = finished.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let best_live = live.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    best_live < sorted[width - 1]
}

/// 余裕が閾値以上なら置き換える。余裕を計算できなかった（`None`）ときは置き換えない。
pub fn accepts(margin: Option<f64>, threshold: f64) -> bool {
    margin.is_some_and(|value| value >= threshold)
}

/// 小数点以下4桁に丸める（Python の `round(x, 4)`）。
///
/// Python は候補ファイルに丸めた余裕を保存し、閾値との比較にもその値を使う。同じ判定にするために丸める。
/// Rust の `{:.4}` は、Python と同じく、2進数の値を正確に10進数にしてから丸める。
pub fn round4(value: f64) -> f64 {
    format!("{value:.4}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn kanji_word_is_kanji_plus_hiragana_with_at_least_one_kanji() {
        assert!(is_kanji_word("追い返さ") && is_kanji_word("以外") && is_kanji_word("々"));
        assert!(!is_kanji_word("ひらがな") && !is_kanji_word("漢字カナ") && !is_kanji_word(""));
    }

    #[test]
    fn katakana_reading_allows_long_vowel_and_small_ke_but_not_empty() {
        assert!(is_katakana_reading("コーヒー") && is_katakana_reading("ヶ"));
        assert!(!is_katakana_reading("") && !is_katakana_reading("カナa") && !is_katakana_reading("かな"));
    }

    #[test]
    fn to_katakana_converts_only_hiragana() {
        assert_eq!(to_katakana("あいう漢Aゖ"), "アイウ漢Aヶ");
    }

    #[test]
    fn changed_segments_strips_common_head_and_tail_first() {
        assert_eq!(
            changed_segments("見当たる", "検討たる"),
            vec![("見当".to_string(), "検討".to_string())]
        );
        assert!(changed_segments("同じ", "同じ").is_empty());
        assert_eq!(
            changed_segments("あいう", "あう"),
            vec![("い".to_string(), String::new())]
        );
    }

    #[test]
    fn kanji_swap_requires_kanji_on_both_sides_of_every_change() {
        assert!(is_kanji_swap("意外", "以外"));
        assert!(!is_kanji_swap("出来る", "できる"));
        assert!(!is_kanji_swap("子供", "子ども"));
        assert!(!is_kanji_swap("以外", "以外"));
        assert!(!is_kanji_swap("以外", "イガイ"));
    }

    #[test]
    fn sentence_span_includes_the_end_mark_and_stops_at_newlines() {
        let text = chars("一文目。二文目！\n三");
        assert_eq!(sentence_span(&text, 0), Some(Span::new(0, 4)));
        assert_eq!(sentence_span(&text, 4), Some(Span::new(4, 8)));
        assert_eq!(sentence_span(&text, 8), Some(Span::new(8, 9)));
        assert_eq!(sentence_span(&text, 9), Some(Span::new(9, 10)));
        assert_eq!(sentence_span(&text, 10), None);
    }

    #[test]
    fn normalize_replaces_half_width_space_and_drops_newlines() {
        assert_eq!(normalize_for_model("a b\nc\u{3000}"), "a\u{3000}bc\u{3000}");
    }

    #[test]
    fn prompt_has_left_and_right_context_limited_to_forty_chars() {
        let left = "左".repeat(45);
        let right = "右".repeat(45);
        let prompt = build_prompt(&left, &right, "ヨミ").unwrap_or_default();
        let expected = format!(
            "\u{ee02}{}\u{ee07}{}\u{ee00}ヨミ\u{ee01}",
            "左".repeat(40),
            "右".repeat(40)
        );
        assert_eq!(prompt, expected);
    }

    #[test]
    fn prompt_omits_empty_context_and_rejects_empty_reading() {
        assert_eq!(build_prompt("", "\n", "ヨミ").as_deref(), Some("\u{ee00}ヨミ\u{ee01}"));
        assert_eq!(build_prompt("左", "", "").as_deref(), None);
    }

    #[test]
    fn best_swap_picks_highest_scoring_kanji_swap_and_first_on_ties() {
        let hypotheses = vec![
            ("できる".to_string(), -0.1),
            ("以外".to_string(), -1.0),
            ("異界".to_string(), -1.0),
            ("意外".to_string(), -0.5),
        ];
        let (text, margin) = best_swap("意外", -2.0, &hypotheses).unwrap_or_default();
        assert_eq!(text, "以外");
        assert!((margin - 1.0).abs() < 1e-12);
        assert_eq!(best_swap("意外", -2.0, &hypotheses[..1]), None);
    }

    #[test]
    fn beam_stops_when_best_live_is_below_width_th_finished() {
        assert!(beam_should_stop(&[], &[], 2));
        assert!(!beam_should_stop(&[-1.0], &[-0.5], 2));
        assert!(beam_should_stop(&[-3.0], &[-0.5, -2.0], 2));
        assert!(!beam_should_stop(&[-2.0], &[-0.5, -2.0], 2));
    }

    #[test]
    fn accepts_needs_a_margin_at_or_above_threshold() {
        assert!(accepts(Some(3.0), 3.0));
        assert!(!accepts(Some(2.9999), 3.0) && !accepts(None, 3.0));
    }

    fn stray(text: &str) -> Vec<String> {
        let chars = chars(text);
        stray_latin_spans(&chars)
            .iter()
            .map(|span| chars[span.start..span.end].iter().collect())
            .collect()
    }

    /// 例は Python（eval/tests/test_zenz_text.py）と共有する。手書きの例だけ
    const STRAY_LATIN_CASES: &str = include_str!("../tests/fixtures/stray_latin.json");

    #[test]
    fn stray_latin_spans_are_latin_runs_touching_japanese() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(STRAY_LATIN_CASES).expect("例の JSON");
        assert!(cases.len() >= 20);
        for case in &cases {
            let text = case["text"].as_str().expect("text");
            let expected: Vec<&str> = case["stray"]
                .as_array()
                .expect("stray")
                .iter()
                .map(|value| value.as_str().expect("文字列"))
                .collect();
            assert_eq!(stray(text), expected, "{text}");
        }
    }

    #[test]
    fn japanese_includes_kana_kanji_and_iteration_marks() {
        for ch in ['あ', 'ア', 'ー', '漢', '々', 'ゝ', 'ゞ', 'ヽ', 'ヾ'] {
            assert!(is_japanese(ch), "{ch}");
        }
    }

    #[test]
    fn combining_marks_are_neither_japanese_nor_latin() {
        // 結合文字の濁点・半濁点（U+3099・U+309A）は、日本語にも英字にも数えない（英字の並びを切るだけ）
        for ch in ['\u{3099}', '\u{309a}'] {
            assert!(!is_japanese(ch) && !is_latin(ch));
        }
        for ch in ['a', 'A', '1', ' ', '。', '𠮷'] {
            assert!(!is_japanese(ch), "{ch}");
        }
    }

    #[test]
    fn touches_any_counts_adjacent_spans() {
        assert!(touches_any(Span::new(3, 5), &[Span::new(5, 6)]));
        assert!(touches_any(Span::new(3, 5), &[Span::new(2, 3)]));
        assert!(touches_any(Span::new(3, 5), &[Span::new(4, 4)]));
        assert!(!touches_any(Span::new(3, 5), &[Span::new(6, 7)]));
        assert!(!touches_any(Span::new(3, 5), &[]));
    }

    #[test]
    fn round4_matches_python_round() {
        assert_eq!(round4(2.99996), 3.0);
        assert_eq!(round4(2.99994), 2.9999);
        assert_eq!(round4(-1.23456), -1.2346);
    }
}
