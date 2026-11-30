//! 子音だけ先に確定して母音が抜けた形（kういう、mう少し、nえ）の窓の読み方。Rust だけ（Python にはない）。
//!
//! 子音と右隣の母音の仮名を続けて打つと別の仮名になる（k + う は「く」）ので、右隣の語を窓に入れる読み方は
//! `window::make_layout` で成り立たない。そこで右隣の語を窓に入れず、英字の並びの直後に母音を1つ足す読み方を作る。
//!
//! 作る条件（すべて）:
//! - 右隣が母音で始まる平仮名の語（読みに戻さない語）で、英字の直後の字が母音の平仮名
//! - 英字の並び＋母音が IME の表の1つの仮名になる（k・sh・ky・n など。git・km のような並びは対象にしない）
//! - 英字の並びの直前が数字・英字でない（「3hあれば」「5mうしろ」の単位、数字のあとの変数の名前は対象にしない）
//!
//! 編集は母音を足すことだけ（費用 `COST_DROPPED`）。ほかの編集は加えない（編集してよい範囲を空にする）。
//! 母音を足しても、左隣の仮名の語はそのまま（窓の仮名が「左隣の語＋足した仮名」になる読み方だけ作る）。
//! 並びが n だけのときは、打ったままの「ん」の読み方も残し、母音を足した読み方と点数で比べる。

use nogoji_core::Span;

use super::kana::{ime_convert, ime_table, VOWELS, VOWEL_KANA};
use super::scripts::Script;
use super::window::{make_layout, neighbour_options, Layout, Neighbour, NeighbourOption, COST_DROPPED};
use crate::zenz_text::is_latin;

/// 「ん」とも読む、1字だけの並び
const LONE_N: &str = "n";
const FULLWIDTH_DIGITS: (char, char) = ('０', '９');

fn len(text: &str) -> usize {
    text.chars().count()
}

/// 英字の並びの直前が数字か英字（単位・変数の名前の一部）。
fn follows_digit_or_latin(chars: &[char], span: Span) -> bool {
    let Some(&before) = span.start.checked_sub(1).and_then(|i| chars.get(i)) else {
        return false;
    };
    before.is_ascii_digit() || (FULLWIDTH_DIGITS.0..=FULLWIDTH_DIGITS.1).contains(&before) || is_latin(before)
}

/// 英字の並び（半角）span の、母音を足す読み方。条件に合わなければ空。
pub(super) fn vowel_rest_layouts(
    chars: &[char],
    span: Span,
    ascii_run: &str,
    left: Option<&Neighbour>,
    right: Option<&Neighbour>,
    scripts: &[Script],
) -> Vec<Layout> {
    let before_vowel = chars.get(span.end).is_some_and(|ch| VOWEL_KANA.contains(*ch));
    if !right.is_some_and(|n| !n.converted) || !before_vowel || follows_digit_or_latin(chars, span) {
        return Vec::new();
    }
    let vowels: Vec<char> = VOWELS
        .chars()
        .filter(|vowel| ime_table().contains_key(&format!("{ascii_run}{vowel}")))
        .collect();
    if vowels.is_empty() {
        return Vec::new();
    }
    let split = (ascii_run.to_string(), String::new(), String::new());
    let mut layouts = Vec::new();
    for left_option in neighbour_options(left) {
        let left_end = match (&left_option.keys, left) {
            (Some(_), Some(n)) => n.start,
            _ => span.start,
        };
        let Some(mut base) = make_layout(&left_option, &NeighbourOption::keep(), &split, (left_end, span.end)) else {
            continue;
        };
        base.pre_focus = (0, 0);
        base.scripts = if left_option.katakana {
            vec![Script::Katakana]
        } else {
            scripts.to_vec()
        };
        let typed = base.pre.clone();
        // 窓の仮名が「左隣の語＋並びの仮名」になる読み方だけ（kan + y + o の「かにょ」、hon + n の「ほん」は作らない）
        let keeps_left =
            |pre: &str, run_keys: &str| ime_convert(pre) == format!("{}{}", left_option.kana, ime_convert(run_keys));
        if ascii_run == LONE_N && keeps_left(&typed, ascii_run) {
            layouts.push(base.clone());
        }
        for &vowel in &vowels {
            let pre = format!("{typed}{vowel}");
            if !keeps_left(&pre, &format!("{ascii_run}{vowel}")) {
                continue;
            }
            layouts.push(Layout {
                pre,
                cost: base.cost + COST_DROPPED,
                head_kept: len(&typed),
                tail_kept: 0,
                ..base.clone()
            });
        }
    }
    layouts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji::window::{gather_candidates, layouts_for, DEFAULT_MAX_DISTANCE};

    fn word(start: usize, surface: &str, reading: &str, converted: bool) -> Neighbour {
        Neighbour {
            start,
            end: start + surface.chars().count(),
            surface: surface.into(),
            readings: vec![reading.into()],
            converted,
        }
    }

    fn chars_of(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    /// 英字の並び span の候補で置き換えた文（並びは候補の順）。
    fn replaced_texts(
        text: &str,
        span: (usize, usize),
        left: Option<Neighbour>,
        right: Option<Neighbour>,
    ) -> Vec<String> {
        let chars = chars_of(text);
        let layouts = layouts_for(&chars, Span::new(span.0, span.1), left.as_ref(), right.as_ref());
        gather_candidates(&chars, &layouts, DEFAULT_MAX_DISTANCE)
            .iter()
            .map(|c| c.replaced(&chars))
            .collect()
    }

    /// 母音を足す読み方だけ（今までの読み方を含めない）。
    fn new_layouts(text: &str, span: (usize, usize), left: Option<Neighbour>, right: Option<Neighbour>) -> Vec<Layout> {
        let chars = chars_of(text);
        let span = Span::new(span.0, span.1);
        let run: String = chars[span.start..span.end].iter().collect();
        let ascii_run = super::super::spans::to_ascii_letters(&run);
        let scripts = [Script::Hiragana];
        vowel_rest_layouts(&chars, span, &ascii_run, left.as_ref(), right.as_ref(), &scripts)
    }

    fn sorted(mut texts: Vec<String>) -> Vec<String> {
        texts.sort();
        texts
    }

    #[test]
    fn a_stray_consonant_before_a_vowel_kana_gets_its_vowel_back() {
        // 「kういう」: k だけが先に確定し、母音が抜けた形。k と「う」を続けて打つと「く」になるので、右の語を窓に入れない
        let texts = replaced_texts("kういう", (0, 1), None, Some(word(1, "う", "う", false)));
        assert_eq!(
            sorted(texts),
            vec!["かういう", "きういう", "くういう", "けういう", "こういう"]
        );
        let texts = replaced_texts("sういう", (0, 1), None, Some(word(1, "う", "う", false)));
        assert!(texts.contains(&"そういう".to_string()), "{texts:?}");
        let texts = replaced_texts("mう少し", (0, 1), None, Some(word(1, "う", "う", false)));
        assert!(texts.contains(&"もう少し".to_string()), "{texts:?}");
        let texts = replaced_texts("dうぞ。", (0, 1), None, Some(word(1, "うぞ", "うぞ", false)));
        assert!(texts.contains(&"どうぞ。".to_string()), "{texts:?}");
    }

    #[test]
    fn the_vowel_goes_right_after_the_consonant_and_the_left_word_stays() {
        // 「この件はsう簡単」: 左隣の「は」は窓に入るが、変わるのは s の直後に足す母音だけ
        let texts = replaced_texts(
            "この件はsう簡単",
            (4, 5),
            Some(word(3, "は", "は", false)),
            Some(word(5, "う", "う", false)),
        );
        assert_eq!(
            sorted(texts),
            vec![
                "この件はさう簡単",
                "この件はしう簡単",
                "この件はすう簡単",
                "この件はせう簡単",
                "この件はそう簡単"
            ]
        );
        // 全角の英字も同じ（キーは半角にして見る）
        let texts = replaced_texts("ｋういう", (0, 1), None, Some(word(1, "う", "う", false)));
        assert!(texts.contains(&"こういう".to_string()), "{texts:?}");
    }

    #[test]
    fn the_right_word_leaves_the_window_only_before_a_vowel_hiragana_word() {
        // 右隣が子音で始まる仮名（kれ）は、右隣を窓に入れる今までの読み方で直せるので、新しい読み方は作らない
        let right = word(1, "れ", "れ", false);
        assert!(new_layouts("kれで", (0, 1), None, Some(right.clone())).is_empty());
        let layouts = layouts_for(&chars_of("kれで"), Span::new(0, 1), None, Some(&right));
        assert!(!layouts.is_empty() && layouts.iter().all(|l| l.end == right.end));
        // 右隣が漢字の語（読みに戻す語）は、もとから右隣を窓に入れない読み方があるので、足さない
        assert!(new_layouts("k絵を", (0, 1), None, Some(word(1, "絵", "え", true))).is_empty());
    }

    #[test]
    fn a_stray_n_before_a_vowel_kana_may_be_a_hatsuon_or_a_syllable() {
        // 「nえ」: 打ったままの「ん」と、母音を足した「ね」の両方を作り、点数で比べる
        let texts = replaced_texts("nえ、駅前", (0, 1), None, Some(word(1, "え", "え", false)));
        assert!(texts.contains(&"んえ、駅前".to_string()), "{texts:?}");
        assert!(texts.contains(&"ねえ、駅前".to_string()), "{texts:?}");
        let texts = replaced_texts("問題nいです", (2, 3), None, Some(word(3, "い", "い", false)));
        assert!(texts.contains(&"問題ないです".to_string()), "{texts:?}");
        // 全角の ｎ も同じ
        let texts = replaced_texts("ｎえ、", (0, 1), None, Some(word(1, "え", "え", false)));
        assert!(texts.contains(&"ねえ、".to_string()), "{texts:?}");
    }

    #[test]
    fn the_typed_reading_is_kept_only_for_a_lone_n_and_never_eats_the_left_word() {
        // 子音1字（k）の打ったままの読み方は英字が残るので作らない
        let layouts = new_layouts("kういう", (0, 1), None, Some(word(1, "う", "う", false)));
        assert_eq!(layouts.len(), 5);
        assert!(layouts.iter().all(|l| l.cost > 0.0));
        // 「ほんnえ」: 左隣の「ほん」を n 1つで打つ読み方（hon + n）は、窓が「ほん」になり n が消えるので作らない。
        // 打ったままの読み方は「ほん」＋「ん」だけ（費用 0）、母音を足す読み方は「ほん」＋な行
        let left = word(0, "ほん", "ほん", false);
        let layouts = new_layouts("ほんnえ", (2, 3), Some(left), Some(word(3, "え", "え", false)));
        let kana: Vec<(String, f64)> = layouts.iter().map(|l| (ime_convert(&l.pre), l.cost)).collect();
        let expected: Vec<(String, f64)> = [
            ("ほんん", 0.0),
            ("ほんな", 2.0),
            ("ほんに", 2.0),
            ("ほんぬ", 2.0),
            ("ほんね", 2.0),
            ("ほんの", 2.0),
        ]
        .iter()
        .map(|(k, c)| (k.to_string(), *c))
        .collect();
        assert_eq!(kana, expected);
    }

    #[test]
    fn units_and_names_after_digits_or_letters_get_no_new_layout() {
        // 数字のあとの単位・変数の名前（3hあれば、5mうしろ、1tあたり）は、母音を足す読み方を作らない
        for (text, span, right) in [
            ("3hあれば", (1, 2), word(2, "あれ", "あれ", false)),
            ("5mうしろ", (1, 2), word(2, "うしろ", "うしろ", false)),
            ("1tあたり", (1, 2), word(2, "あたり", "あたり", false)),
            ("３hあれば", (1, 2), word(2, "あれ", "あれ", false)),
        ] {
            assert!(new_layouts(text, span, None, Some(right)).is_empty(), "{text}");
        }
        // 直前が仮名・漢字・文の頭なら作る
        assert!(!new_layouts("問題nいです", (2, 3), None, Some(word(3, "い", "い", false))).is_empty());
        assert!(!new_layouts("kういう", (0, 1), None, Some(word(1, "う", "う", false))).is_empty());
    }

    #[test]
    fn latin_words_before_a_vowel_kana_keep_the_right_word_in_the_window() {
        // 英字の並び＋母音が1つの仮名にならない並び（英単語・単位）には、母音を足す読み方を作らない
        for (text, span, right) in [
            ("PDFおくって", (0, 3), word(3, "おくっ", "おくっ", false)),
            ("5kmある", (1, 3), word(3, "ある", "ある", false)),
            ("Zoomいける", (0, 4), word(4, "いける", "いける", false)),
            ("gitあとで", (0, 3), word(3, "あと", "あと", false)),
        ] {
            assert!(new_layouts(text, span, None, Some(right.clone())).is_empty(), "{text}");
            let layouts = layouts_for(&chars_of(text), Span::new(span.0, span.1), None, Some(&right));
            if text.starts_with("git") {
                // 小文字の語は、今までの読み方（英単語を残して前を直すなど）が残る。どれも右隣を窓に入れる
                assert!(
                    !layouts.is_empty() && layouts.iter().all(|l| l.end == right.end),
                    "{text}"
                );
            } else {
                // PDF・km・Zoom は、今までも読み方がない（右隣の「お」「あ」「い」と続けると別の仮名になる）
                assert!(layouts.is_empty(), "{text}");
            }
        }
    }
}
