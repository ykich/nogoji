//! 意図どおりの直し（`intent_fix`。Rust だけ）を、アプリの経路（`Pipeline::proofread`）と `Pipeline::finish_stage2` で、
//! 偽物のモデルと解析器で確かめる。文はすべてこの試験のために作ったもの。

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{FakeAnalyzer, FakeGenerator, FakeZenz};
use nogoji_core::{DetailedMorpheme, KeptEdit, Morpheme, ReadingError, RevertReason};
use nogoji_model::intent_fix::IntentFixSkip;
use nogoji_model::kana_style::KanaStyleSettings;
use nogoji_model::pipeline::{finish_scored, Pipeline};
use nogoji_model::q_format::PromptPart;
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::romaji_full::{LineScore, LineScorer};
use nogoji_model::{Analyzer, Generation, ModelError, ProofreadError, Stage1Settings, TextGenerator};

/// 段階2 に渡す文（「を」を「そ」と打ち間違えた）
const TYPED: &str = "メールそ送った";
/// 段階2 の出力（「そ」を消した）
const STAGE2: &str = "メール送った";
const INTENDED: &str = "メールを送った";

/// 決めた行だけに点数を返す採点。知らない行は試験の失敗にする。`cancel_after` の行を採点したら、取り消しの旗を立てる。
struct TableScorer {
    scores: HashMap<String, f64>,
    cancel_after: Option<(&'static str, &'static AtomicBool)>,
}

impl LineScorer for TableScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        if let Some((_, cancel)) = self.cancel_after.filter(|(after, _)| *after == line) {
            cancel.store(true, Ordering::Relaxed);
        }
        let log_prob = *self
            .scores
            .get(line)
            .unwrap_or_else(|| panic!("決めていない行を採点した: {line:?}"));
        Ok(LineScore {
            log_prob,
            tokens: 1,
            chars: line.chars().count(),
            end_log_prob: 0.0,
        })
    }
}

struct ScoringGenerator<F: FnMut(&str) -> String> {
    inner: FakeGenerator<F>,
    scorer: TableScorer,
}

impl<F: FnMut(&str) -> String> TextGenerator for ScoringGenerator<F> {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        self.inner.count_tokens(text)
    }

    fn generate(&mut self, prompt: &[PromptPart], max: usize, cancel: &AtomicBool) -> Result<Generation, ModelError> {
        self.inner.generate(prompt, max, cancel)
    }

    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        Some(&mut self.scorer)
    }
}

/// 決めた文だけを、決めた形態素に分ける解析器（ほかの文は、文全体を1つの名詞にする）。ほかの関数は `FakeAnalyzer`。
struct DetailedAnalyzer {
    inner: FakeAnalyzer,
    table: HashMap<String, Vec<DetailedMorpheme>>,
}

/// 形態素の並び（表記, 品詞の1つ目, 品詞の2つ目, 辞書にない語か）。位置は表記の長さから決める。
fn morphemes(parts: &[(&str, &str, &str, bool)]) -> Vec<DetailedMorpheme> {
    let mut position = 0;
    parts
        .iter()
        .map(|&(surface, pos0, pos1, oov)| {
            let length = surface.chars().count();
            let morpheme = Morpheme {
                surface: surface.to_string(),
                reading: String::new(),
                start: position,
                end: position + length,
                pos: vec![pos0.to_string(), pos1.to_string()],
            };
            position += length;
            DetailedMorpheme {
                morpheme,
                oov,
                dictionary_form: surface.to_string(),
            }
        })
        .collect()
}

impl DetailedAnalyzer {
    fn new() -> Self {
        let mut table = HashMap::new();
        let typed = [("メール", "名詞", "普通名詞", false), ("そ", "名詞", "普通名詞", true)];
        let rest = [("送っ", "動詞", "一般", false), ("た", "助動詞", "*", false)];
        table.insert(TYPED.to_string(), morphemes(&[typed.as_slice(), &rest].concat()));
        let intended = [("メール", "名詞", "普通名詞", false), ("を", "助詞", "格助詞", false)];
        table.insert(INTENDED.to_string(), morphemes(&[intended.as_slice(), &rest].concat()));
        Self {
            inner: FakeAnalyzer::new(&[]),
            table,
        }
    }
}

impl Analyzer for DetailedAnalyzer {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        self.inner.tokenize(text)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        self.inner.reading(text)
    }

    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        self.inner.tokenize_with_oov(text)
    }

    fn tokenize_detailed(&self, text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
        let whole = || morphemes(&[(text, "名詞", "普通名詞", false)]);
        Ok(Some(self.table.get(text).cloned().unwrap_or_else(whole)))
    }
}

/// 段階2 を渡さないときの型（呼ばれない）。
type NoStage2 = ScoringGenerator<fn(&str) -> String>;

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn generator() -> ScoringGenerator<impl FnMut(&str) -> String> {
    let scores = [(INTENDED, -10.0), (TYPED, -30.0), (STAGE2, -20.0)];
    ScoringGenerator {
        inner: FakeGenerator::new(|line: &str| line.replace("そ送", "送")),
        scorer: TableScorer {
            scores: scores.iter().map(|&(line, score)| (line.to_string(), score)).collect(),
            cancel_after: None,
        },
    }
}

fn pipeline<A: Analyzer, G: TextGenerator>(analyzer: A, generator: Option<G>) -> Pipeline<FakeZenz, A, G> {
    let mut pipeline = Pipeline::new(FakeZenz::default(), analyzer, generator, Stage1Settings::default());
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    pipeline
}

#[test]
fn intent_fix_runs_on_the_app_path_after_the_score_gate_and_replaces_the_overlapping_stage2_edit() {
    let mut app = pipeline(DetailedAnalyzer::new(), Some(generator()));
    let result = app.proofread(TYPED, &never()).expect("校閲");
    assert_eq!(result.stage2.as_ref().map(|s| s.text.as_str()), Some(STAGE2));
    assert_eq!(result.final_text, INTENDED);
    let outcome = result.outcome.as_ref().expect("絞り込み");
    let fix = KeptEdit {
        start: 3,
        end: 4,
        before: "そ".to_string(),
        after: "を".to_string(),
    };
    assert_eq!(outcome.kept, vec![fix]);
    let reverted: Vec<(usize, usize, &str, RevertReason)> = result
        .reverted()
        .iter()
        .map(|r| (r.start, r.end, r.after.as_str(), r.reason))
        .collect();
    assert_eq!(reverted, vec![(3, 4, "", RevertReason::ReplacedByIntentFix)]);
    let record = result.intent_fix.as_ref().expect("記録");
    assert_eq!(
        (record.chosen.as_slice(), record.skipped, record.proposals.len()),
        ([0].as_slice(), None, 1)
    );
    assert_eq!(record.proposals[0].lp_cand, Some(-10.0));
    assert!(result.timings.intent_fix_ms.is_some());
    // 段階2 の採点で戻す処理は、段階2 の変更を残した（上げ幅 10）
    assert_eq!(result.score_gate.map(|stats| stats.reverted_lines), Some(0));

    // run_dataset の filtered の行の経路も同じ結果になる
    let mut filtered = pipeline(DetailedAnalyzer::new(), Some(generator()));
    let finished = filtered.finish_stage2(TYPED, STAGE2, &never()).expect("絞り込み");
    assert_eq!(&finished.outcome, outcome);
    assert_eq!(finished.intent_fix.as_ref(), Some(record));
}

#[test]
fn intent_fix_is_skipped_and_recorded_without_a_detailed_analyzer() {
    let mut app = pipeline(FakeAnalyzer::new(&[]), Some(generator()));
    let result = app.proofread(TYPED, &never()).expect("校閲");
    assert_eq!(result.final_text, STAGE2);
    let record = result.intent_fix.as_ref().expect("記録");
    assert_eq!(record.skipped, Some(IntentFixSkip::NotImplemented));
    assert!(record.proposals.is_empty());
}

#[test]
fn intent_fix_does_not_run_without_a_scorer_or_stage2() {
    let plain = FakeGenerator::new(|line: &str| line.replace("そ送", "送"));
    let mut no_scorer = pipeline(DetailedAnalyzer::new(), Some(plain));
    let result = no_scorer.proofread(TYPED, &never()).expect("校閲");
    assert_eq!(result.final_text, STAGE2);
    assert_eq!((result.intent_fix.as_ref(), result.timings.intent_fix_ms), (None, None));

    let none: Option<NoStage2> = None;
    let mut stage1_only = pipeline(DetailedAnalyzer::new(), none);
    let result = stage1_only.proofread(TYPED, &never()).expect("校閲");
    assert_eq!(result.final_text, TYPED);
    assert_eq!((result.intent_fix.as_ref(), result.timings.intent_fix_ms), (None, None));
}

#[test]
fn intent_fix_does_not_run_in_finish_scored() {
    let mut scorer = generator().scorer;
    let finished = finish_scored(TYPED, STAGE2, &[], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, STAGE2);
    assert_eq!(finished.intent_fix, None);
}

#[test]
fn intent_fix_stops_on_the_app_path_when_cancelled_after_the_score_gate() {
    // 採点で戻す処理の最後の採点（元の行）の後に取り消す。その後の意図どおりの直しが、見つける途中で止まる
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut cancelling = generator();
    cancelling.scorer.cancel_after = Some((TYPED, &CANCEL));
    let mut app = pipeline(DetailedAnalyzer::new(), Some(cancelling));
    // ひらがなにする処理も取り消しを確かめるので、止めて、意図どおりの直しで止まることを確かめる
    app.set_kana_style_settings(KanaStyleSettings { enabled: false });
    let result = app.proofread(TYPED, &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)), "{result:?}");
}
