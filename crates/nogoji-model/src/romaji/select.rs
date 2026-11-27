//! 採点する候補の選び方、変換した表記のまとめ方、採用の判断、採点の範囲。Python の `romaji_fix` の 7 と同じ。

use nogoji_core::{overlaps_any, protected_spans, Edit, Morpheme, Span};

use super::ordered::OrderedMap;
use super::spans::{is_katakana, to_ascii_letters, to_hiragana};
use super::window::{Candidate, Layout, Neighbour};
use crate::zenz_text::{is_hiragana, is_japanese, is_latin, sentence_span};
use nogoji_core::has_kanji;

/// 仮名の候補をモデルで採点する上限（費用の小さい順）。読みに戻した候補は別に数える
pub const MAX_PLAIN_SCORED: usize = 150;
pub const MAX_REVERTED_SCORED: usize = 60;
/// 採点に使う右側の文脈の長さ（窓の後ろ、文の終わりまで）
pub const RIGHT_CONTEXT_CHARS: usize = 12;
pub const MAX_READINGS: usize = 3;
const LONG_VOWEL_MARK: char = 'ー';

/// 採点の上限で切ったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Truncated {
    pub plain: bool,
    pub reverted: bool,
}

/// 採点する候補。通常の候補と、隣の漢字語を読みに戻した候補で、上限を別々にかける（並びは保つ）。
pub fn select_for_scoring(
    candidates: Vec<Candidate>,
    max_plain: usize,
    max_reverted: usize,
) -> (Vec<Candidate>, Truncated) {
    let (reverted, plain): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(|c| c.layout.reverted);
    let truncated = Truncated {
        plain: plain.len() > max_plain,
        reverted: reverted.len() > max_reverted,
    };
    let mut selected: Vec<Candidate> = plain.into_iter().take(max_plain).collect();
    selected.extend(reverted.into_iter().take(max_reverted));
    (selected, truncated)
}

/// (窓の開始, 窓の終わり, 置き換え後の表記)
pub type FormKey = (usize, usize, String);

/// 変換で得た表記のうち、まだ採点していないもの。同じ表記を複数の候補が作ったら、費用の一番安い候補を使う。
pub(crate) fn merge_converted(
    known: &OrderedMap<FormKey, (Candidate, f64)>,
    produced: Vec<(Candidate, Vec<String>)>,
) -> Vec<(FormKey, Candidate)> {
    let mut found: OrderedMap<FormKey, Candidate> = OrderedMap::new();
    for (candidate, surfaces) in produced {
        for surface in surfaces {
            let key = (candidate.layout.start, candidate.layout.end, surface);
            if known.contains_key(&key) {
                continue;
            }
            found.insert_if_cheaper(key, candidate.clone(), |c| c.cost);
        }
    }
    found.into_entries()
}

/// 範囲ごとの選んだ置き換え（採用の判断に使う）。
#[derive(Debug, Clone, PartialEq)]
pub struct SpanChoice {
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// 小数点以下3桁に丸めた余裕（Python と同じ）
    pub margin: f64,
}

/// 余裕が threshold 以上の置き換えを、余裕の大きい順に、重ならないものだけ選ぶ（位置の順に返す。余裕つき）。
pub fn choose_edits(choices: &[SpanChoice], threshold: f64) -> Vec<SpanChoice> {
    let mut ranked: Vec<&SpanChoice> = choices.iter().filter(|c| c.margin >= threshold).collect();
    ranked.sort_by(|a, b| b.margin.total_cmp(&a.margin));
    let mut chosen: Vec<SpanChoice> = Vec::new();
    for choice in ranked {
        let spans: Vec<Span> = chosen.iter().map(|c| Span::new(c.start, c.end)).collect();
        if !overlaps_any(Span::new(choice.start, choice.end), &spans) {
            chosen.push(choice.clone());
        }
    }
    // Python の sorted(chosen)（(開始, 終わり, 置き換え後) の順）と同じ
    chosen.sort_by(|a, b| (a.start, a.end, &a.text).cmp(&(b.start, b.end, &b.text)));
    chosen
}

impl SpanChoice {
    pub fn edit(&self) -> Edit {
        Edit::new(self.start, self.end, self.text.clone())
    }
}

/// 言語モデルで採点する範囲。prefix は全候補で共通の左側、続きは窓の先頭から right_end まで。
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub prefix: String,
    pub window_start: usize,
    pub right_end: usize,
}

impl Scope {
    pub fn around(chars: &[char], candidates: &[Candidate]) -> Scope {
        let window_start = candidates.iter().map(|c| c.layout.start).min().unwrap_or(0);
        let window_end = candidates.iter().map(|c| c.layout.end).max().unwrap_or(window_start);
        let start_span = sentence_span(chars, window_start).unwrap_or(Span::new(window_start, window_start));
        let last = window_end.saturating_sub(1).max(window_start);
        let end_span = sentence_span(chars, last).unwrap_or(Span::new(window_end, window_end));
        let sentence_start = start_span.start.min(window_start);
        let sentence_end = end_span.end.max(window_end);
        Scope {
            prefix: chars[sentence_start..window_start].iter().collect(),
            window_start,
            right_end: sentence_end.min(window_end + RIGHT_CONTEXT_CHARS),
        }
    }

    /// 窓を replacement に置き換えた続き。layout が `None` なら元の文のまま。
    pub fn continuation(&self, chars: &[char], layout: Option<&Layout>, replacement: &str) -> String {
        match layout {
            None => chars[self.window_start..self.right_end].iter().collect(),
            Some(layout) => {
                let before: String = chars[self.window_start..layout.start].iter().collect();
                let after: String = chars[layout.end..self.right_end].iter().collect();
                format!("{before}{replacement}{after}")
            }
        }
    }
}

/// 半角で変換させた表記の中の英単語を、利用者が書いたままの字（全角など）に戻す（最初の1か所）。
pub fn restore_core_width(surface: &str, core: &str) -> String {
    let ascii_core = to_ascii_letters(core);
    if core.is_empty() || ascii_core == core {
        return surface.to_string();
    }
    surface.replacen(&ascii_core, core, 1)
}

pub fn latin_letters(text: &str) -> String {
    text.chars().filter(|&ch| is_latin(ch)).collect()
}

/// 語の読みの候補。文中の読みに、辞書にある別の読みを足す（平仮名と長音記号だけのもの、最大3つ）。
///
/// `dictionary` は、辞書で表記がちょうど `surface` の語の読み（片仮名）。Python の `ReadingLookup.readings`。
pub fn readings(in_context: &str, dictionary: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if !in_context.is_empty() {
        found.push(to_hiragana(in_context));
    }
    found.extend(dictionary.iter().map(|reading| to_hiragana(reading)));
    let mut unique: Vec<String> = Vec::new();
    for reading in found {
        if !unique.contains(&reading) {
            unique.push(reading);
        }
    }
    unique
        .into_iter()
        .filter(|r| !r.is_empty() && r.chars().all(|ch| is_hiragana(ch) || ch == LONG_VOWEL_MARK))
        .take(MAX_READINGS)
        .collect()
}

/// 隣の語を窓に入れられる形にする。日本語の文字だけの語でなければ `None`。
///
/// `lookup` は表記から辞書の読み（片仮名）を引く関数。漢字・片仮名を含む語だけに使う。
pub fn make_neighbour<E>(
    morpheme: &Morpheme,
    protected: &[Span],
    lookup: &mut impl FnMut(&str) -> Result<Vec<String>, E>,
) -> Result<Option<Neighbour>, E> {
    let surface = &morpheme.surface;
    if surface.is_empty() || !surface.chars().all(is_japanese) {
        return Ok(None);
    }
    if overlaps_any(Span::new(morpheme.start, morpheme.end), protected) {
        return Ok(None);
    }
    let converted = has_kanji(surface) || surface.chars().any(is_katakana);
    let found = if converted {
        readings(&morpheme.reading, &lookup(surface)?)
    } else {
        vec![to_hiragana(surface)]
    };
    if found.is_empty() {
        return Ok(None);
    }
    Ok(Some(Neighbour {
        start: morpheme.start,
        end: morpheme.end,
        surface: surface.clone(),
        readings: found,
        converted,
    }))
}

/// 英字の範囲の左右の語（左は範囲の直前で終わる最初の語、右は直後で始まる最初の語）。
pub fn neighbours_of<E>(
    text: &str,
    morphemes: &[Morpheme],
    span: Span,
    lookup: &mut impl FnMut(&str) -> Result<Vec<String>, E>,
) -> Result<(Option<Neighbour>, Option<Neighbour>), E> {
    let protected = protected_spans(text);
    let left = match morphemes.iter().find(|m| m.end == span.start) {
        Some(m) => make_neighbour(m, &protected, lookup)?,
        None => None,
    };
    let right = match morphemes.iter().find(|m| m.start == span.end) {
        Some(m) => make_neighbour(m, &protected, lookup)?,
        None => None,
    };
    Ok((left, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(start: usize, end: usize, text: &str, margin: f64) -> SpanChoice {
        SpanChoice {
            start,
            end,
            text: text.into(),
            margin,
        }
    }

    #[test]
    fn choose_edits_applies_only_margins_at_or_above_the_threshold() {
        let choices = [choice(0, 1, "あ", 5.0), choice(3, 4, "い", 1.0)];
        assert_eq!(choose_edits(&choices, 2.0), vec![choice(0, 1, "あ", 5.0)]);
    }

    #[test]
    fn choose_edits_drops_overlaps_keeping_the_larger_margin() {
        let choices = [choice(0, 3, "あ", 3.0), choice(2, 5, "い", 6.0)];
        assert_eq!(choose_edits(&choices, 0.0), vec![choice(2, 5, "い", 6.0)]);
    }

    #[test]
    fn a_fullwidth_core_is_restored_after_halfwidth_conversion() {
        assert_eq!(restore_core_width("Ｄｒｉｖｅの", "Ｄｒｉｖｅ"), "Ｄｒｉｖｅの");
        assert_eq!(restore_core_width("Driveの", "Ｄｒｉｖｅ"), "Ｄｒｉｖｅの");
        assert_eq!(restore_core_width("Driveの", "Drive"), "Driveの");
    }

    #[test]
    fn readings_put_the_reading_in_context_first_and_drop_non_kana() {
        let dictionary = vec![
            "ミチ".to_string(),
            "ドウ".to_string(),
            "ミチ".to_string(),
            "X".to_string(),
        ];
        assert_eq!(readings("ミチ", &dictionary), vec!["みち", "どう"]);
        let many: Vec<String> = ["ア", "イ", "ウ", "エ"].iter().map(|s| s.to_string()).collect();
        assert_eq!(readings("", &many).len(), MAX_READINGS);
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    use crate::romaji::scripts::Script;
    use crate::romaji::window::UNCHANGED;

    fn fake(cost: f64, reverted: bool, kana: &str) -> Candidate {
        let layout = Layout {
            start: 0,
            end: 1,
            pre: String::new(),
            core: String::new(),
            post: String::new(),
            pre_focus: (0, 0),
            post_focus: (0, 0),
            cost,
            reverted,
            left_kana: String::new(),
            left_keys: 0,
            right_kana: String::new(),
            right_keys: 0,
            head_kept: UNCHANGED,
            tail_kept: UNCHANGED,
            scripts: vec![Script::Hiragana],
        };
        Candidate {
            layout,
            kana: kana.into(),
            reading: kana.into(),
            cost,
        }
    }

    #[test]
    fn reverted_candidates_are_capped_separately_from_plain_ones() {
        let mut candidates: Vec<Candidate> = (0..5).map(|i| fake(0.0, false, &format!("あ{i}"))).collect();
        candidates.extend((0..3).map(|i| fake(4.0, true, &format!("い{i}"))));
        let (selected, truncated) = select_for_scoring(candidates, 2, 2);
        let kana: Vec<&str> = selected.iter().map(|c| c.kana.as_str()).collect();
        assert_eq!(kana, vec!["あ0", "あ1", "い0", "い1"]);
        assert_eq!(
            truncated,
            Truncated {
                plain: true,
                reverted: true
            }
        );
        let (one, none) = select_for_scoring(vec![fake(0.0, false, "あ")], 2, 2);
        assert_eq!((one.len(), none), (1, Truncated::default()));
    }

    #[test]
    fn merging_converted_forms_keeps_the_cheapest_candidate_and_skips_scored_ones() {
        let (cheap, dear) = (fake(2.0, true, "か"), fake(4.0, true, "が"));
        let found = merge_converted(
            &OrderedMap::new(),
            vec![
                (dear, vec!["蚊".into()]),
                (cheap.clone(), vec!["蚊".into(), "可".into()]),
            ],
        );
        let costs: Vec<(String, f64)> = found.iter().map(|(key, c)| (key.2.clone(), c.cost)).collect();
        assert_eq!(costs, vec![("蚊".to_string(), 2.0), ("可".to_string(), 2.0)]);
        let mut known = OrderedMap::new();
        known.insert((0, 1, "か".to_string()), (cheap.clone(), -1.0));
        let found = merge_converted(&known, vec![(cheap, vec!["か".into(), "蚊".into()])]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0 .2, "蚊");
    }
}
