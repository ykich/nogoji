//! 全文ローマ字の段階を、流れ（`Pipeline::proofread`）の中で、偽のモデルで確かめる。
//! 全文ローマ字 → 段階1 → romaji 段階 → （段階2）の順で、romaji 段階の設定でまとめて切り替わること。
//! 段階2 のモデルが採点できるときだけ、全文ローマ字の段階の直後に判定役を通すこと。
//!
//! 文はこの試験のために作ったもの。

mod common;

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{FakeAnalyzer, FakeGenerator};
use nogoji_model::q_format::PromptPart;
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::romaji_full::table::bundled_table;
use nogoji_model::romaji_full::user_words::parse_user_words_text;
use nogoji_model::romaji_full::{
    run_romaji_full, LineScore, LineScorer, RomajiFullError, UserWordTables, VerdictCounts, DEFAULT_THRESHOLD,
};
use nogoji_model::zenz_text::{INPUT_TAG, OUTPUT_TAG};
use nogoji_model::{Generation, KanaKanjiModel, ModelError, Pipeline, ProofreadError, Stage1Settings, TextGenerator};

/// 読みを決まった表記に変える。採点は、英字1字につき −3、それ以外の字につき −1（Python の FakeModel と同じ）。
#[derive(Default)]
struct Converter {
    overflow: bool,
    /// 変換で llama.cpp のエラーを返す（段階を飛ばして先へ進むかの試験用）
    fail: bool,
    greedy_calls: Cell<usize>,
    /// この回数だけ変換したら、取り消しの旗を立てる
    cancel_after: Option<(usize, &'static AtomicBool)>,
    /// 英字1字の重みを 1 にする（既定は 3。英字の語を仮名にする候補が、romaji 段階で勝ちすぎないように）
    light_latin: bool,
}

const CONVERSIONS: [(&str, &str); 3] = [
    ("アシタハヤスミ", "明日は休み"),
    ("キョウハ", "今日は"),
    ("ノキジヲカイタ", "の記事を書いた"),
];

impl KanaKanjiModel for Converter {
    fn score_outputs(&mut self, _prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        let latin = if self.light_latin { 1.0 } else { 3.0 };
        let weight = |ch: char| if ch.is_ascii_alphabetic() { latin } else { 1.0 };
        Ok(outputs.iter().map(|o| -o.chars().map(weight).sum::<f64>()).collect())
    }

    fn beam(&mut self, _prompt: &str, _width: usize, _max: usize) -> Result<Vec<(String, f64)>, ModelError> {
        Ok(Vec::new())
    }

    fn greedy(&mut self, prompt: &str, _max: usize, _cancel: &AtomicBool) -> Result<Option<String>, ModelError> {
        if self.overflow {
            return Err(ModelError::ContextOverflow {
                tokens: 2000,
                limit: 1024,
            });
        }
        if self.fail {
            return Err(ModelError::Llama {
                operation: "評価",
                message: "偽の失敗".to_string(),
            });
        }
        self.greedy_calls.set(self.greedy_calls.get() + 1);
        if let Some((after, flag)) = self.cancel_after {
            if self.greedy_calls.get() >= after {
                flag.store(true, Ordering::Relaxed);
            }
        }
        let reading = prompt
            .split(INPUT_TAG)
            .nth(1)
            .map(|r| r.trim_end_matches(OUTPUT_TAG))
            .unwrap_or_default();
        let found = CONVERSIONS
            .iter()
            .find(|(from, _)| *from == reading)
            .map(|(_, to)| to.to_string());
        Ok(Some(found.unwrap_or_else(|| reading.to_string())))
    }
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

type Echo = FakeGenerator<fn(&str) -> String>;

fn pipeline(model: Converter) -> Pipeline<Converter, FakeAnalyzer, Echo> {
    Pipeline::new(model, FakeAnalyzer::new(&[]), None, Stage1Settings::default())
}

#[test]
fn full_romaji_runs_before_the_romaji_stage_and_feeds_it() {
    let mut pipeline = pipeline(Converter::default());
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "明日は休み");
    assert_eq!(full.converted_runs(), 1);
    // romaji 段階は、全文ローマ字の段階の出力を受け取る（直すものはない）
    assert_eq!(result.romaji.as_ref().expect("romaji 段階を通す").text, "明日は休み");
    assert_eq!(result.stage2_input(), "明日は休み");
    assert_eq!(result.final_text, "明日は休み");
    assert!(result.timings.romaji_full_ms.is_some() && result.timings.romaji_ms.is_some());
}

#[test]
fn stage1_sees_the_converted_text() {
    // 全文ローマ字の段階は段階1 より先（段階1 と後の段階は、ローマ字のままでなく日本語を受け取る）
    let mut pipeline = pipeline(Converter::default());
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    assert_eq!(result.stage1.text, "明日は休み");
}

#[test]
fn turning_romaji_off_skips_both_romaji_stages() {
    let mut pipeline = pipeline(Converter::default());
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    assert!(result.romaji_full.is_none() && result.romaji.is_none());
    assert_eq!(result.timings.romaji_full_ms, None);
    assert_eq!(result.stage1.text, "ashitahayasumi");
    assert_eq!(result.final_text, "ashitahayasumi");
}

#[test]
fn stage2_receives_the_converted_text() {
    let mut pipeline = Pipeline::new(
        Converter::default(),
        FakeAnalyzer::new(&[]),
        Some(FakeGenerator::new(str::to_string as fn(&str) -> String)),
        Stage1Settings::default(),
    );
    let result = pipeline.proofread("kyouha 1 nichi", &never()).expect("校閲");
    assert!(result.stage2_ran());
    assert!(result.stage2_input().starts_with("今日は"), "{}", result.stage2_input());
    assert_eq!(result.stage2_input(), result.romaji_full.as_ref().expect("全文").text);
}

#[test]
fn context_overflow_is_recorded_and_the_run_is_kept() {
    let mut model = Converter {
        overflow: true,
        ..Converter::default()
    };
    let analyzer = FakeAnalyzer::new(&[]);
    let output = run_romaji_full(&mut model, &analyzer, "ashitahayasumi", DEFAULT_THRESHOLD, &never()).expect("段階");
    assert_eq!(output.text, "ashitahayasumi");
    let record = &output.records[0];
    assert!(
        record.reason.as_deref().is_some_and(|r| r.starts_with("overflow: ")),
        "{record:?}"
    );
    // Python では例外で抜けるので、変換の数は記録に残らない
    assert!(record.invalid_conversions.is_none() && record.original_lm.is_none());
    assert_eq!(record.segmentations, Some(1));
}

#[test]
fn cancelling_stops_the_stage() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut model = Converter {
        cancel_after: Some((1, &CANCEL)),
        ..Converter::default()
    };
    let analyzer = FakeAnalyzer::new(&[]);
    let result = run_romaji_full(
        &mut model,
        &analyzer,
        "kyouha ashitahayasumi desu",
        DEFAULT_THRESHOLD,
        &CANCEL,
    );
    assert!(matches!(result, Err(RomajiFullError::Cancelled)), "{result:?}");
}

#[test]
fn cancelling_the_full_romaji_stage_cancels_the_proofread() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut pipeline = pipeline(Converter {
        cancel_after: Some((1, &CANCEL)),
        ..Converter::default()
    });
    let result = pipeline.proofread("kyouha ashitahayasumi desu", &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)), "{result:?}");
}

#[test]
fn output_windows_cover_each_replacement_in_the_output() {
    let mut model = Converter::default();
    let analyzer = FakeAnalyzer::new(&[]);
    let output = run_romaji_full(
        &mut model,
        &analyzer,
        "kyouha, ashitahayasumi.",
        DEFAULT_THRESHOLD,
        &never(),
    )
    .expect("段階");
    assert_eq!(output.text, "今日は、明日は休み。");
    let chars: Vec<char> = output.text.chars().collect();
    let texts: Vec<String> = output
        .output_windows()
        .iter()
        .map(|w| chars[w.start..w.end].iter().collect())
        .collect();
    assert_eq!(texts, ["今日は、", "明日は休み。"]);
}

#[test]
fn stage2_changes_inside_converted_runs_are_reverted() {
    let respond: fn(&str) -> String = |line| line.replace("休み", "休日").replace("よね", "よな");
    let mut pipeline = Pipeline::new(
        Converter::default(),
        FakeAnalyzer::new(&[]),
        Some(FakeGenerator::new(respond)),
        Stage1Settings::default(),
    );
    let result = pipeline.proofread("ashitahayasumiですよね。", &never()).expect("校閲");
    assert_eq!(result.stage2_input(), "明日は休みですよね。");
    // 全文ローマ字の段階が直した所（明日は休み）は戻し、離れた所（よね → よな）は残す
    assert_eq!(result.final_text, "明日は休みですよな。");
    assert!(result
        .reverted()
        .iter()
        .all(|r| r.reason == nogoji_core::RevertReason::RomajiFixed));
    assert_eq!(result.reverted().len(), 1);
}

#[test]
fn a_failing_full_romaji_stage_is_skipped_and_the_rest_runs() {
    let mut pipeline = pipeline(Converter {
        fail: true,
        ..Converter::default()
    });
    let result = pipeline
        .proofread("ashitahayasumi", &never())
        .expect("段階を飛ばして先へ進む");
    assert!(result.romaji_full.is_none());
    assert!(result
        .romaji_full_error
        .as_deref()
        .is_some_and(|e| e.contains("偽の失敗")));
    assert!(result.romaji.is_some(), "romaji 段階は通す");
    assert_eq!(result.final_text, "ashitahayasumi");
}

/// 利用者の語（Zenn。この試験のために作った語）で直した並びは、くっついた語の表記も含めて段階2 から守る。
#[test]
fn stage2_changes_to_a_respelled_user_word_are_reverted() {
    let respond: fn(&str) -> String = |line| line.replace("Zenn", "禅");
    // 既定の重みでは、後の romaji 段階が Zenn の enn を仮名にする（偽のモデルの採点のため。全文ローマ字の段階の外）
    let model = Converter {
        light_latin: true,
        ..Converter::default()
    };
    let mut pipeline = Pipeline::new(
        model,
        FakeAnalyzer::new(&[]),
        Some(FakeGenerator::new(respond)),
        Stage1Settings::default(),
    );
    let words = parse_user_words_text("Zenn\n");
    pipeline.set_user_words(UserWordTables::new(&words, bundled_table()));
    assert_eq!(pipeline.user_words().len(), 1);
    let result = pipeline.proofread("zennnokiji wo kaita", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "Zennの記事を書いた");
    assert_eq!(full.output_windows(), [nogoji_core::Span::new(0, 11)]);
    assert_eq!(result.stage2_input(), "Zennの記事を書いた");
    assert_eq!(result.final_text, "Zennの記事を書いた");
    assert!(!result.reverted().is_empty());
    // 語を外すと、次の呼び出しから当てない
    pipeline.set_user_words(UserWordTables::default());
    let result = pipeline.proofread("zennnokiji wo kaita", &never()).expect("校閲");
    assert_ne!(result.romaji_full.as_ref().expect("全文").text, "Zennの記事を書いた");
}

/// 段階2 のモデルの偽物に、判定役の採点（表の行はその値、ほかは 0）を足したもの。
struct Judging {
    generator: Echo,
    scores: Vec<(&'static str, f64)>,
    /// 採点を失敗させる（判定役は「点数なし」にして変換を残す）
    fail: bool,
    /// 採点したら取り消しの旗を立てる
    cancel: Option<&'static AtomicBool>,
    calls: usize,
}

impl Judging {
    fn new(respond: fn(&str) -> String, scores: &[(&'static str, f64)]) -> Self {
        Self {
            generator: FakeGenerator::new(respond),
            scores: scores.to_vec(),
            fail: false,
            cancel: None,
            calls: 0,
        }
    }
}

impl LineScorer for Judging {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.calls += 1;
        if let Some(flag) = self.cancel {
            flag.store(true, Ordering::Relaxed);
        }
        if self.fail {
            return Err(ModelError::EmptyPrompt);
        }
        let found = self
            .scores
            .iter()
            .find(|(text, _)| *text == line)
            .map_or(0.0, |(_, v)| *v);
        let chars = line.chars().count();
        Ok(LineScore {
            log_prob: found,
            tokens: chars,
            chars,
            end_log_prob: 0.0,
        })
    }
}

impl TextGenerator for Judging {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        self.generator.count_tokens(text)
    }

    fn generate(&mut self, prompt: &[PromptPart], max: usize, cancel: &AtomicBool) -> Result<Generation, ModelError> {
        self.generator.generate(prompt, max, cancel)
    }

    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        Some(self)
    }
}

/// 段階2 は「休み」→「休日」と、末尾の「m」→「n」に書き換える（直した並びの中なら戻される）。
fn rewrite(line: &str) -> String {
    line.replace("休み", "休日").replace("yasumi", "yasuni")
}

fn judging_pipeline(judging: Judging) -> Pipeline<Converter, FakeAnalyzer, Judging> {
    Pipeline::new(
        Converter::default(),
        FakeAnalyzer::new(&[]),
        Some(judging),
        Stage1Settings::default(),
    )
}

#[test]
fn the_judge_reverts_a_less_natural_run_before_stage1_and_stops_protecting_it() {
    let judging = Judging::new(rewrite, &[("ashitahayasumi", -10.0), ("明日は休み", -30.0)]);
    let mut pipeline = judging_pipeline(judging);
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "ashitahayasumi");
    assert_eq!(full.converted_runs(), 0);
    assert_eq!(VerdictCounts::of(&full.records).veto, 1);
    assert_eq!(full.records[0].reason.as_deref(), Some("judge-veto"));
    assert_eq!(result.stage1.text, "ashitahayasumi", "段階1 は判定の後の文を受け取る");
    assert!(result.timings.romaji_judge_ms.is_some());
    // 戻した並びは守らないので、段階2 の直し（m → n）は残る
    assert_eq!(result.final_text, "ashitahayasuni");
    assert!(result.reverted().is_empty());
}

#[test]
fn a_kept_run_stays_converted_and_protected() {
    let judging = Judging::new(rewrite, &[("ashitahayasumi", -30.0), ("明日は休み", -10.0)]);
    let mut pipeline = judging_pipeline(judging);
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "明日は休み");
    assert_eq!(VerdictCounts::of(&full.records).keep, 1);
    assert_eq!(result.final_text, "明日は休み", "直した並びの中の段階2 の直しは戻す");
    assert_eq!(result.reverted().len(), 1);
}

#[test]
fn a_failing_scorer_keeps_the_conversion() {
    let mut judging = Judging::new(rewrite, &[]);
    judging.fail = true;
    let mut pipeline = judging_pipeline(judging);
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "明日は休み");
    assert_eq!(VerdictCounts::of(&full.records).unscored, 1);
}

#[test]
fn without_a_scorer_there_is_no_judge() {
    let respond: fn(&str) -> String = |line| line.to_string();
    let mut pipeline = Pipeline::new(
        Converter::default(),
        FakeAnalyzer::new(&[]),
        Some(FakeGenerator::new(respond)),
        Stage1Settings::default(),
    );
    let result = pipeline.proofread("ashitahayasumi", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert_eq!(full.text, "明日は休み");
    assert!(full.records.iter().all(|r| r.judge.is_none()));
    assert_eq!(result.timings.romaji_judge_ms, None);
}

#[test]
fn the_judge_can_be_cancelled() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut judging = Judging::new(rewrite, &[]);
    judging.cancel = Some(&CANCEL);
    let mut pipeline = judging_pipeline(judging);
    let result = pipeline.proofread("ashitahayasumi", &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)), "{result:?}");
}

#[test]
fn without_runs_to_judge_there_is_no_judge_time() {
    let judging = Judging::new(rewrite, &[]);
    let mut pipeline = judging_pipeline(judging);
    let result = pipeline.proofread("明日は休み", &never()).expect("校閲");
    let full = result.romaji_full.as_ref().expect("全文ローマ字の段階を通す");
    assert!(full.records.iter().all(|r| r.judge.is_none()));
    assert_eq!(result.timings.romaji_judge_ms, None, "ログの judge_ms は -");
}
