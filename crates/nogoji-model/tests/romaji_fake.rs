//! romaji 段階の採点の組み立てと選び方を、偽の言語モデルで確かめる（Python の test_romaji_fix.py の偽モデルの試験と同じ）。
//! 文はすべてこの試験のために作ったもの。

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

use nogoji_core::{Morpheme, ReadingError};
use nogoji_model::romaji::scripts::Script;
use nogoji_model::romaji::select::Scope;
use nogoji_model::romaji::window::{Candidate, Layout, UNCHANGED};
use nogoji_model::romaji::{run_romaji, ROMAJI_THRESHOLD};
use nogoji_model::zenz_text::{to_katakana, LEFT_CONTEXT_TAG};
use nogoji_model::{Analyzer, KanaKanjiModel, ModelError, ProofreadError};

/// 英字1字ごとに大きく減点し、好きな文字列を含めば加点する。呼ばれ方を記録する。
struct FakeModel {
    liked: Vec<&'static str>,
    bonus: f64,
    prefers_letters: bool,
    /// 仮名漢字変換（ビーム探索）が返す表記
    conversions: Vec<&'static str>,
    calls: RefCell<Vec<(String, Vec<String>)>>,
}

impl FakeModel {
    fn new(liked: &[&'static str], bonus: f64) -> Self {
        Self {
            liked: liked.to_vec(),
            bonus,
            prefers_letters: false,
            conversions: Vec::new(),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn score(&self, text: &str) -> f64 {
        let letters = text.chars().filter(|ch| ch.is_ascii_alphabetic()).count() as f64;
        if self.prefers_letters {
            return letters * 10.0;
        }
        let bonus: f64 = self
            .liked
            .iter()
            .filter(|word| text.contains(*word))
            .map(|_| self.bonus)
            .sum();
        -10.0 * letters - 0.1 * text.chars().count() as f64 + bonus
    }
}

impl KanaKanjiModel for FakeModel {
    fn score_outputs(&mut self, prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        self.calls
            .borrow_mut()
            .push((prompt.to_string(), outputs.iter().map(|s| s.to_string()).collect()));
        Ok(outputs.iter().map(|output| self.score(output)).collect())
    }

    fn beam(&mut self, _prompt: &str, _width: usize, _max: usize) -> Result<Vec<(String, f64)>, ModelError> {
        Ok(self.conversions.iter().map(|s| (s.to_string(), -1.0)).collect())
    }

    /// 全文ローマ字の段階の変換。空を返す（変換の候補を作らないので、全文ローマ字の段階は何も直さない。
    /// この試験は romaji 段階を見る。全文ローマ字の段階を通した流れは tests/romaji_full_pipeline.rs）。
    fn greedy(&mut self, _prompt: &str, _max: usize, _cancel: &AtomicBool) -> Result<Option<String>, ModelError> {
        Ok(Some(String::new()))
    }
}

/// 英字の並びと、それ以外の文字1字ずつに分ける。読みは平仮名を片仮名にしたもの。辞書は引かない。
struct FakeAnalyzer;

impl Analyzer for FakeAnalyzer {
    /// この偽の解析器に、辞書にない語はない。
    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        Ok(self.tokenize(text)?.into_iter().map(|m| (m, false)).collect())
    }

    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        let chars: Vec<char> = text.chars().collect();
        let mut morphemes = Vec::new();
        let mut position = 0;
        while position < chars.len() {
            let end = if chars[position].is_ascii_alphabetic() {
                (position..chars.len())
                    .find(|&i| !chars[i].is_ascii_alphabetic())
                    .unwrap_or(chars.len())
            } else {
                position + 1
            };
            let surface: String = chars[position..end].iter().collect();
            morphemes.push(Morpheme {
                reading: to_katakana(&surface),
                surface,
                start: position,
                end,
                pos: vec!["名詞".to_string()],
            });
            position = end;
        }
        Ok(morphemes)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        Ok(to_katakana(text))
    }
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn fix(model: &mut FakeModel, text: &str, threshold: f64) -> String {
    run_romaji(model, &FakeAnalyzer, text, threshold, &never())
        .expect("romaji")
        .text
}

#[test]
fn the_margin_is_positive_when_the_fix_scores_better_than_the_original() {
    let mut model = FakeModel::new(&["さむく"], 5.0);
    let output = run_romaji(&mut model, &FakeAnalyzer, "今日はさmくて眠い。", 0.0, &never()).expect("romaji");
    let choice = output.spans[0].choice.clone().expect("候補あり");
    assert!(choice.margin > 0.0);
    assert_eq!(output.text, "今日はさむくて眠い。");
    assert_eq!(output.edits.len(), 1);
}

#[test]
fn the_margin_is_negative_when_every_candidate_scores_worse() {
    let mut model = FakeModel::new(&[], 0.0);
    model.prefers_letters = true;
    let output = run_romaji(&mut model, &FakeAnalyzer, "今日はさmくて眠い。", 0.0, &never()).expect("romaji");
    assert!(output.spans[0].choice.as_ref().is_some_and(|c| c.margin < 0.0));
    assert_eq!(output.text, "今日はさmくて眠い。");
}

#[test]
fn the_original_and_the_candidates_share_the_left_context_and_the_right_end() {
    let mut model = FakeModel::new(&["さむく"], 5.0);
    let text = "今日はさmくて眠い。";
    fix(&mut model, text, 0.0);
    let calls = model.calls.borrow();
    let prompts: std::collections::BTreeSet<&String> = calls.iter().map(|(p, _)| p).collect();
    assert_eq!(prompts.len(), 1);
    assert!(prompts.iter().all(|p| p.starts_with(LEFT_CONTEXT_TAG)));
    assert!(calls.iter().flat_map(|(_, o)| o).all(|c| c.ends_with("眠い。")));
    let original: String = text.chars().skip(3).collect();
    assert_eq!(calls[0].1[0], original);
}

#[test]
fn two_spans_in_one_text_are_fixed_together() {
    let mut model = FakeModel::new(&["さむく", "ねむった"], 5.0);
    assert_eq!(
        fix(&mut model, "今日はさmくてねmったね。", 0.0),
        "今日はさむくてねむったね。"
    );
}

#[test]
fn an_english_word_keeps_its_letters_and_only_the_tail_is_converted() {
    let mut model = FakeModel::new(&["iPadで"], 100.0);
    assert_eq!(fix(&mut model, "写真はiPadde撮った。", 0.0), "写真はiPadで撮った。");
}

#[test]
fn fullwidth_letters_are_scored_as_halfwidth_but_kept_in_the_output() {
    let mut model = FakeModel::new(&["Driveの"], 100.0);
    let output = fix(&mut model, "資料はＤｒｉｖｅｎｏフォルダ。", 0.0);
    let calls = model.calls.borrow();
    assert!(!calls
        .iter()
        .any(|(p, o)| p.contains('Ｄ') || o.iter().any(|c| c.contains('Ｄ'))));
    assert_eq!(output, "資料はＤｒｉｖｅのフォルダ。");
}

#[test]
fn the_default_threshold_is_six() {
    assert_eq!(ROMAJI_THRESHOLD, 6.0);
    // 余裕は約 9（英字1字ぶんの 10 − 母音を足す費用 2 + 好きな語 1）。閾値 6 なら当て、閾値 20 なら当てない
    let text = "今日はさmくて眠い。";
    let mut model = FakeModel::new(&["さむく"], 1.0);
    assert_eq!(fix(&mut model, text, ROMAJI_THRESHOLD), text.replace('m', "む"));
    let mut model = FakeModel::new(&["さむく"], 1.0);
    assert_eq!(fix(&mut model, text, 20.0), text);
}

#[test]
fn scoring_stops_when_cancelled() {
    let mut model = FakeModel::new(&["さむく"], 5.0);
    let result = run_romaji(
        &mut model,
        &FakeAnalyzer,
        "今日はさmくて眠い。",
        0.0,
        &AtomicBool::new(true),
    );
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

fn layout(start: usize, end: usize) -> Layout {
    Layout {
        start,
        end,
        pre: String::new(),
        core: String::new(),
        post: String::new(),
        pre_focus: (0, 0),
        post_focus: (0, 0),
        cost: 0.0,
        reverted: false,
        left_kana: String::new(),
        left_keys: 0,
        right_kana: String::new(),
        right_keys: 0,
        head_kept: UNCHANGED,
        tail_kept: UNCHANGED,
        scripts: vec![Script::Hiragana],
    }
}

#[test]
fn scope_covers_every_candidate_window_and_stops_at_the_sentence_end() {
    let text = "前の文。今日はさmくて眠い。次の文。";
    let chars: Vec<char> = text.chars().collect();
    let candidate = |l: Layout| Candidate {
        layout: l,
        kana: "x".into(),
        reading: "x".into(),
        cost: 0.0,
    };
    let scope = Scope::around(&chars, &[candidate(layout(6, 10)), candidate(layout(8, 9))]);
    assert_eq!(scope.prefix, "今日");
    assert_eq!(scope.window_start, 6);
    let next = text.chars().position(|ch| ch == '次').unwrap_or(0);
    assert_eq!(scope.right_end, next.min(10 + 12));
}

// --- 校閲の流れ（段階1 → romaji → 段階2 → 絞り込み） -------------------------------------------

use nogoji_model::pipeline::proofread_full;
use nogoji_model::q_format::PromptPart;
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::{FinishReason, Generation, Pipeline, Stage1Settings, TextGenerator};

/// 行を関数で書き換える段階2。受け取った行を記録する。
struct Echo<F: FnMut(&str) -> String> {
    respond: F,
    seen: Vec<String>,
}

impl<F: FnMut(&str) -> String> TextGenerator for Echo<F> {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        Ok(text.chars().count())
    }

    fn generate(&mut self, prompt: &[PromptPart], _max: usize, _cancel: &AtomicBool) -> Result<Generation, ModelError> {
        let line = match prompt.get(4) {
            Some(PromptPart::Text(text)) => text.clone(),
            _ => String::new(),
        };
        self.seen.push(line.clone());
        let text = (self.respond)(&line);
        Ok(Generation {
            completion_tokens: text.chars().count(),
            text,
            finish: FinishReason::Stop,
            prompt_tokens: 1,
        })
    }
}

/// 関数ポインタで答える段階2（型を書くとき用）
type PlainEcho = Echo<fn(&str) -> String>;

const TYPO: &str = "今日はさmくて眠い。";
const FIXED: &str = "今日はさむくて眠い。";

#[test]
fn stage2_reads_the_romaji_output_and_the_filter_keeps_the_romaji_fix() {
    let mut model = FakeModel::new(&["さむく"], 5.0);
    // 段階2 は「眠い」を大きく書き換える（3字以上なので絞り込みで戻る）。戻す先は romaji の出力
    let mut echo = Echo {
        respond: |line: &str| line.replace("眠い", "ねむたい"),
        seen: Vec::new(),
    };
    let romaji = RomajiSettings::default();
    let result = proofread_full(
        &mut model,
        &FakeAnalyzer,
        Some(&mut echo),
        TYPO,
        &Stage1Settings::default(),
        &romaji,
        &never(),
    )
    .expect("校閲");
    assert_eq!(echo.seen, vec![FIXED.to_string()]);
    assert_eq!(result.final_text, FIXED);
    assert_eq!(result.romaji_edits().len(), 1);
    assert_eq!(result.romaji_edits()[0].after, "さむく");
    assert_eq!(result.reverted().len(), 1);
}

#[test]
fn with_romaji_off_the_flow_is_exactly_the_old_one() {
    let mut model = FakeModel::new(&["さむく"], 5.0);
    let mut echo = Echo {
        respond: |line: &str| line.to_string(),
        seen: Vec::new(),
    };
    let off = RomajiSettings { enabled: false };
    let result = proofread_full(
        &mut model,
        &FakeAnalyzer,
        Some(&mut echo),
        TYPO,
        &Stage1Settings::default(),
        &off,
        &never(),
    )
    .expect("校閲");
    assert_eq!(echo.seen, vec![TYPO.to_string()]);
    assert_eq!(result.final_text, TYPO);
    assert!(result.romaji.is_none() && result.romaji_edits().is_empty());
    assert_eq!(result.timings.romaji_ms, None);
}

#[test]
fn stage1_only_still_runs_romaji_when_it_is_on() {
    let none: Option<PlainEcho> = None;
    let mut pipeline = Pipeline::new(
        FakeModel::new(&["さむく"], 5.0),
        FakeAnalyzer,
        none,
        Stage1Settings::default(),
    );
    assert!(pipeline.romaji_settings().enabled);
    let result = pipeline.proofread(TYPO, &never()).expect("校閲");
    assert_eq!(result.final_text, FIXED);
    assert!(!result.stage2_ran());
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    assert_eq!(pipeline.proofread(TYPO, &never()).expect("校閲").final_text, TYPO);
}

#[test]
fn the_romaji_stage_reports_its_own_time() {
    let none: Option<PlainEcho> = None;
    let mut pipeline = Pipeline::new(
        FakeModel::new(&["さむく"], 5.0),
        FakeAnalyzer,
        none,
        Stage1Settings::default(),
    );
    let result = pipeline.proofread(TYPO, &never()).expect("校閲");
    let romaji_ms = result.timings.romaji_ms.expect("romaji 段階を通した");
    assert!(romaji_ms >= 0.0 && result.timings.total_ms >= romaji_ms);
    assert!(result.romaji.as_ref().is_some_and(|r| r.spans.len() == 1));
}

/// 漢字1字ずつの語に読みを持たせ、辞書の読みも返す形態素解析（隣の漢字語を読みに戻す経路を試す）。
struct DictAnalyzer {
    readings: Vec<(&'static str, &'static str)>,
}

impl Analyzer for DictAnalyzer {
    /// この偽の解析器に、辞書にない語はない。
    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        Ok(self.tokenize(text)?.into_iter().map(|m| (m, false)).collect())
    }

    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        let mut morphemes = FakeAnalyzer.tokenize(text)?;
        for morpheme in &mut morphemes {
            if let Some((_, reading)) = self.readings.iter().find(|(s, _)| *s == morpheme.surface) {
                morpheme.reading = reading.to_string();
            }
        }
        Ok(morphemes)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        Ok(to_katakana(text))
    }

    fn dictionary_readings(&self, surface: &str) -> Result<Vec<String>, ReadingError> {
        Ok(self
            .readings
            .iter()
            .filter(|(s, _)| *s == surface)
            .map(|(_, r)| r.to_string())
            .collect())
    }
}

#[test]
fn a_reverted_kanji_neighbour_is_converted_but_the_kana_neighbour_stays_kana() {
    // 「k輪」の「輪」を読み（わ）に戻すと「かわ」。変換の表記のうち、元が仮名の「く」を漢字にしたものは捨てる
    let analyzer = DictAnalyzer {
        readings: vec![("輪", "ワ")],
    };
    let mut model = FakeModel::new(&["く川"], 100.0);
    model.conversions = vec!["く川", "区川"];
    let text = "昔はよくk輪で遊んだ。";
    let output = run_romaji(&mut model, &analyzer, text, 0.0, &never()).expect("romaji");
    let span = &output.spans[0];
    assert!(span.shortlist > 0 && span.converted_forms > 0);
    assert_eq!(output.text, "昔はよく川で遊んだ。");
    assert!(!output.spans.iter().flat_map(|s| &s.top).any(|t| t.text.contains('区')));
}

#[test]
fn a_conversion_that_changes_the_latin_letters_is_dropped() {
    let analyzer = DictAnalyzer {
        readings: vec![("撮", "ト")],
    };
    let mut model = FakeModel::new(&["iPadで撮", "IPADで撮"], 100.0);
    model.conversions = vec!["IPADで撮"];
    let output = run_romaji(&mut model, &analyzer, "写真はiPadde撮った。", 0.0, &never()).expect("romaji");
    assert!(!output.text.contains("IPAD"));
}

#[test]
fn too_many_latin_spans_are_partly_skipped_and_reported() {
    use nogoji_model::romaji::MAX_LATIN_SPANS;
    // 「あxい」を 70 回つなげる（英字の範囲が 70 個）
    let text = "あxい".repeat(70);
    let mut model = FakeModel::new(&[], 0.0);
    let output = run_romaji(&mut model, &FakeAnalyzer, &text, ROMAJI_THRESHOLD, &never()).expect("romaji");
    assert_eq!(output.spans.len(), MAX_LATIN_SPANS);
    assert_eq!(output.skipped_spans, 70 - MAX_LATIN_SPANS);
    let short = run_romaji(&mut model, &FakeAnalyzer, "あxい", ROMAJI_THRESHOLD, &never()).expect("romaji");
    assert_eq!(short.skipped_spans, 0);
}

// --- 段階2 は、romaji 段階が直した所（窓と、それに接する所）を書き換えない -------------------------------

fn run_with_stage2(text: &str, respond: fn(&str) -> String) -> nogoji_model::ProofreadResult {
    run_with_stage2_liking(&["さむく"], 5.0, text, respond)
}

fn run_with_stage2_liking(
    liked: &[&'static str],
    bonus: f64,
    text: &str,
    respond: fn(&str) -> String,
) -> nogoji_model::ProofreadResult {
    let mut model = FakeModel::new(liked, bonus);
    let mut echo = Echo {
        respond,
        seen: Vec::new(),
    };
    let romaji = RomajiSettings::default();
    proofread_full(
        &mut model,
        &FakeAnalyzer,
        Some(&mut echo),
        text,
        &Stage1Settings::default(),
        &romaji,
        &never(),
    )
    .expect("校閲")
}

#[test]
fn a_stage2_change_inside_the_romaji_window_is_reverted() {
    let result = run_with_stage2(TYPO, |line| line.replace("さむく", "さぶく"));
    assert_eq!(result.final_text, FIXED);
    let reverted = result.reverted();
    assert_eq!(reverted.len(), 1);
    assert_eq!(reverted[0].reason, nogoji_core::RevertReason::RomajiFixed);
}

#[test]
fn a_stage2_change_touching_the_romaji_window_is_reverted() {
    // 窓（さむく）のすぐ前の「は」を書き換える。窓に接するので戻す
    let result = run_with_stage2(TYPO, |line| line.replace("はさむく", "がさむく"));
    assert_eq!(result.final_text, FIXED);
    assert!(result
        .reverted()
        .iter()
        .all(|r| r.reason == nogoji_core::RevertReason::RomajiFixed));
}

#[test]
fn a_stage2_change_away_from_the_romaji_window_is_kept() {
    let text = "今日はさmくてねむいよね。";
    let result = run_with_stage2(text, |line| line.replace("よね", "よな"));
    assert_eq!(result.final_text, "今日はさむくてねむいよな。");
    assert!(result.reverted().is_empty());
}

#[test]
fn without_romaji_edits_the_filter_is_unchanged() {
    // romaji 段階が何も直さない文では、段階2 の小さな変更はそのまま残る
    let result = run_with_stage2("今日はねむいよね。", |line| line.replace("よね", "よな"));
    assert_eq!(result.final_text, "今日はねむいよな。");
}

// romaji の窓が 2 つあり、前の窓の直しで文字数が 1 減る（「はiPadde」7 文字 →「はiPadで」6 文字）。
// 後ろの窓は段階2 の基準の文で 11..14（さむく）。ずらし忘れると 12..15 になる。
const TWO_WINDOWS: &str = "写真はiPadde撮ってさmくてねむいよね。";
const TWO_WINDOWS_FIXED: &str = "写真はiPadで撮ってさむくてねむいよね。";
const TWO_WINDOWS_LIKED: [&str; 2] = ["iPadで", "さむく"];
const STRONG_BONUS: f64 = 100.0;

fn edit_both_windows(line: &str) -> String {
    line.replace("iPadで", "iPadに").replace("さむく", "さぶく")
}

fn edit_windows_and_their_edges(line: &str) -> String {
    // 「撮って」の「て」(10) は正しい窓 11..14 に接するので戻す。ずれた窓 12..15 には接しない。
    // 「てねむい」の「ね」(15) は正しい窓に接しないので残す。ずれた窓には接する。
    edit_both_windows(line)
        .replace("撮って", "撮っで")
        .replace("てねむい", "てなむい")
        .replace("よね", "よな")
}

fn reverted_spans(result: &nogoji_model::ProofreadResult) -> Vec<(usize, usize, &str, &str)> {
    result
        .reverted()
        .iter()
        .map(|r| (r.start, r.end, r.before.as_str(), r.after.as_str()))
        .collect()
}

#[test]
fn reverts_line_up_with_windows_shifted_by_an_earlier_length_change() {
    let result = run_with_stage2_liking(
        &TWO_WINDOWS_LIKED,
        STRONG_BONUS,
        TWO_WINDOWS,
        edit_windows_and_their_edges,
    );
    assert_eq!(result.romaji_edits().len(), 2);
    assert_eq!(result.stage2_input(), TWO_WINDOWS_FIXED);
    assert_eq!(
        reverted_spans(&result),
        vec![(7, 8, "で", "に"), (10, 11, "て", "で"), (12, 13, "む", "ぶ")]
    );
    assert!(result
        .reverted()
        .iter()
        .all(|r| r.reason == nogoji_core::RevertReason::RomajiFixed));
    // 残した 2 か所（ね→な）は、基準の文の正しい位置に当たる
    assert_eq!(result.final_text, "写真はiPadで撮ってさむくてなむいよな。");
}

#[test]
fn when_every_stage2_change_is_reverted_the_outcome_stays_filtered_and_equals_the_base() {
    let result = run_with_stage2_liking(&TWO_WINDOWS_LIKED, STRONG_BONUS, TWO_WINDOWS, edit_both_windows);
    let outcome = result.outcome.as_ref().expect("段階2 の結果");
    assert_eq!(outcome.status, nogoji_core::Stage2Status::Filtered);
    assert!(outcome.kept.is_empty());
    assert_eq!(outcome.reverted.len(), 2);
    assert_eq!(outcome.text, result.stage2_input());
    assert_eq!(result.final_text, TWO_WINDOWS_FIXED);
}

// --- 母音の仮名の直前の n は、全文ローマ字の段階でなく romaji 段階が決める ---------------------------------

/// 流れ全体（全文ローマ字の段階 → 段階1 → romaji 段階 → 段階2）を通し、全文ローマ字の段階が n を並びにしないことと、
/// romaji 段階の結果の文を返す。
fn lone_n_result(liked: &'static str, text: &str) -> String {
    let result = run_with_stage2_liking(&[liked], 30.0, text, |line| line.to_string());
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert!(full.records.is_empty(), "{text}: 全文ローマ字の段階が n を並びにした");
    result.final_text
}

#[test]
fn a_lone_n_before_a_vowel_kana_is_decided_by_the_romaji_stage() {
    // 「nえ」は「ねえ」（母音を足す読み方）、「げnいん」は「げんいん」（打ったままの「ん」）。どちらも点数で決まる
    assert_eq!(lone_n_result("ねえ", "nえ、駅前"), "ねえ、駅前");
    assert_eq!(lone_n_result("げんいん", "げnいん"), "げんいん");
}
