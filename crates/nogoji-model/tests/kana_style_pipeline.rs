//! ひらがなにする処理（`kana_style`。Rust だけ）が、アプリの経路（`Pipeline::proofread`）の最後に通ることを、偽物のモデルで確かめる。
//! 語ごとの条件は nogoji-core の試験（tests/kana_style.rs）。文はすべてこの試験のために作ったもの。

mod common;

use std::sync::atomic::AtomicBool;

use common::{FakeAnalyzer, FakeGenerator, FakeZenz};
use nogoji_core::{KanaEdit, Morpheme, ReadingError};
use nogoji_model::kana_style::KanaStyleSettings;
use nogoji_model::pipeline::{proofread_full, Pipeline};
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::{Analyzer, ProofreadError, Stage1Settings};

type Generator = FakeGenerator<fn(&str) -> String>;

const INPUT: &str = "殆どおわつた。";
/// 段階2 が「つ」を「っ」に直した文（段階2 は漢字を足さないので、仮名だけの直し）
const STAGE2: &str = "殆どおわった。";
const FINAL: &str = "ほとんどおわった。";

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn analyzer() -> FakeAnalyzer {
    FakeAnalyzer::new(&[]).with_word("殆ど", "ホトンド", "名詞,普通名詞,副詞可能,*,*,*")
}

fn stage2(line: &str) -> String {
    line.replace("つた", "った")
}

fn pipeline_with_stage2() -> Pipeline<FakeZenz, FakeAnalyzer, Generator> {
    Pipeline::new(
        FakeZenz::default(),
        analyzer(),
        Some(FakeGenerator::new(stage2 as fn(&str) -> String)),
        Stage1Settings::default(),
    )
}

fn hotondo() -> KanaEdit {
    KanaEdit {
        start: 0,
        end: 2,
        before: "殆ど".to_string(),
        after: "ほとんど".to_string(),
    }
}

#[test]
fn the_step_runs_last_on_the_text_the_other_stages_made_and_records_its_edits() {
    let mut pipeline = pipeline_with_stage2();
    assert!(pipeline.kana_style_settings().enabled, "既定で通す");
    let result = pipeline.proofread(INPUT, &never()).expect("校閲");
    // 段階2 と絞り込みの結果はそのまま（ひらがなにする前の文）
    assert_eq!(result.outcome.as_ref().map(|o| o.text.as_str()), Some(STAGE2));
    assert_eq!(result.final_text, FINAL);
    let kana = result.kana_style.as_ref().expect("通した");
    assert_eq!(kana.edits, [hotondo()]);
    assert!(!kana.failed);
    assert!(result.timings.kana_style_ms.is_some());
}

#[test]
fn with_the_setting_off_the_text_stays_as_the_other_stages_made_it() {
    let mut pipeline = pipeline_with_stage2();
    pipeline.set_kana_style_settings(KanaStyleSettings { enabled: false });
    let result = pipeline.proofread(INPUT, &never()).expect("校閲");
    assert_eq!(result.final_text, STAGE2);
    assert_eq!(result.kana_style, None);
    assert_eq!(result.timings.kana_style_ms, None);
    // 戻すと次の呼び出しから効く
    pipeline.set_kana_style_settings(KanaStyleSettings::default());
    assert_eq!(pipeline.proofread(INPUT, &never()).expect("校閲").final_text, FINAL);
}

#[test]
fn the_step_also_runs_without_stage2() {
    let none: Option<Generator> = None;
    let mut pipeline = Pipeline::new(FakeZenz::default(), analyzer(), none, Stage1Settings::default());
    let result = pipeline.proofread(INPUT, &never()).expect("校閲");
    assert_eq!(result.final_text, "ほとんどおわつた。");
    assert_eq!(result.kana_style.map(|kana| kana.edits), Some(vec![hotondo()]));
}

#[test]
fn the_stage1_threshold_does_not_change_the_step() {
    // 修正の強さは段階1 の閾値だけを変える
    for threshold in [2.0, 3.0] {
        let mut pipeline = pipeline_with_stage2();
        pipeline.set_stage1_settings(Stage1Settings::new(threshold).expect("閾値"));
        assert_eq!(pipeline.proofread(INPUT, &never()).expect("校閲").final_text, FINAL);
    }
}

#[test]
fn the_entry_points_kept_for_comparison_with_python_do_not_run_the_step() {
    let mut zenz = FakeZenz::default();
    let mut generator: Generator = FakeGenerator::new(stage2);
    let romaji = RomajiSettings { enabled: true };
    let result = proofread_full(
        &mut zenz,
        &analyzer(),
        Some(&mut generator),
        INPUT,
        &Stage1Settings::default(),
        &romaji,
        &never(),
    )
    .expect("校閲");
    assert_eq!(result.final_text, STAGE2);
    assert_eq!(result.kana_style, None);
}

/// 段階2 の後の文（「った」を含む文）だけ解析に失敗する形態素解析。
struct FailsOnFinalText(FakeAnalyzer);

impl Analyzer for FailsOnFinalText {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        if text.contains("った") {
            return Err(ReadingError::new("試験用の失敗"));
        }
        self.0.tokenize(text)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        self.0.reading(text)
    }

    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        if text.contains("った") {
            return Err(ReadingError::new("試験用の失敗"));
        }
        self.0.tokenize_with_oov(text)
    }
}

#[test]
fn a_tokenizer_failure_skips_the_step_but_keeps_the_other_edits() {
    let mut pipeline = Pipeline::new(
        FakeZenz::default(),
        FailsOnFinalText(analyzer()),
        Some(FakeGenerator::new(stage2 as fn(&str) -> String)),
        Stage1Settings::default(),
    );
    let result = pipeline.proofread(INPUT, &never()).expect("校閲は失敗しない");
    assert_eq!(result.final_text, STAGE2);
    let kana = result.kana_style.expect("通そうとした");
    assert!(kana.failed);
    assert!(kana.edits.is_empty());
}

#[test]
fn a_cancelled_proofread_returns_cancelled_rather_than_a_partial_text() {
    let mut pipeline = pipeline_with_stage2();
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        pipeline.proofread(INPUT, &cancelled),
        Err(ProofreadError::Cancelled)
    ));
}
