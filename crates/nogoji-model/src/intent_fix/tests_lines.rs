//! 意図どおりの直しの、行ごとの流れの試験（決めた文だけを分ける偽の解析器と、偽の採点を使う）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{
    apply_edits, DetailedMorpheme, Morpheme, ReadingError, RevertReason, Span, Stage2Outcome, Stage2Status,
};

use super::tests::{as_edits, kept};
use super::{apply_intent_fix, Blocked, IntentFixOutput, IntentFixSkip, LineSkip, LineSkipReason, MAX_PROPOSALS};
use crate::error::{ModelError, ProofreadError};
use crate::romaji_full::{LineScore, LineScorer};
use crate::stage1::Analyzer;

/// 決めた行だけに点数を返す採点。`failing` の行は想定外の失敗、知らない行は「空の行」（想定内の失敗）にする。
#[derive(Default)]
struct FakeScorer {
    scores: HashMap<String, f64>,
    failing: Vec<String>,
    calls: Vec<String>,
}

impl FakeScorer {
    fn new(scores: &[(&str, f64)]) -> Self {
        Self {
            scores: scores.iter().map(|&(line, score)| (line.to_string(), score)).collect(),
            ..Self::default()
        }
    }
}

impl LineScorer for FakeScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.calls.push(line.to_string());
        if self.failing.iter().any(|failing| failing == line) {
            return Err(ModelError::Llama {
                operation: "試験",
                message: "失敗".to_string(),
            });
        }
        let log_prob = *self.scores.get(line).ok_or(ModelError::EmptyPrompt)?;
        Ok(LineScore {
            log_prob,
            tokens: 0,
            chars: 0,
            end_log_prob: 0.0,
        })
    }
}

type Part<'a> = (&'a str, &'a str, &'a str, bool);

/// 形態素の並び（表記, 品詞の1つ目, 品詞の2つ目, 辞書にない語か）と、つないだ文。位置は表記の長さから決める。
fn morphemes(parts: &[Part]) -> (String, Vec<DetailedMorpheme>) {
    let mut position = 0;
    let list = parts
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
        .collect();
    (parts.iter().map(|part| part.0).collect(), list)
}

/// 決めた文だけを決めた形態素に分ける解析器。ほかの文は、文全体を1つの名詞（辞書にある語）にする。
#[derive(Default)]
struct TableAnalyzer<'a> {
    table: HashMap<String, Vec<DetailedMorpheme>>,
    /// この文の解析は失敗にする
    failing: Option<String>,
    /// 解析を呼ばれたら、この取り消しの旗を立てる
    cancel_on_call: Option<&'a AtomicBool>,
}

impl TableAnalyzer<'_> {
    fn with(mut self, parts: &[Part]) -> Self {
        let (text, list) = morphemes(parts);
        self.table.insert(text, list);
        self
    }

    /// 「(前)メールそ送った(後)」と「(前)メールを送った(後)」を足す。
    fn with_mail(self, before: &[Part<'static>], after: &[Part<'static>]) -> Self {
        let mail = |particle: Part<'static>| -> Vec<Part<'static>> {
            let middle = [
                ("メール", "名詞", "普通名詞", false),
                particle,
                ("送っ", "動詞", "一般", false),
            ];
            [before, &middle, &[("た", "助動詞", "*", false)], after].concat()
        };
        self.with(&mail(("そ", "名詞", "普通名詞", true)))
            .with(&mail(("を", "助詞", "格助詞", false)))
    }
}

impl Analyzer for TableAnalyzer<'_> {
    fn tokenize(&self, _text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        Err(ReadingError::new("試験"))
    }

    fn reading(&self, _text: &str) -> Result<String, ReadingError> {
        Err(ReadingError::new("試験"))
    }

    fn tokenize_with_oov(&self, _text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        Err(ReadingError::new("試験"))
    }

    fn tokenize_detailed(&self, text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
        if let Some(cancel) = self.cancel_on_call {
            cancel.store(true, Ordering::Relaxed);
        }
        if self.failing.as_deref() == Some(text) {
            return Err(ReadingError::new("試験"));
        }
        let whole = || morphemes(&[(text, "名詞", "普通名詞", false)]).1;
        Ok(Some(self.table.get(text).cloned().unwrap_or_else(whole)))
    }
}

/// 辞書形を求められない解析器（`tokenize_detailed` は既定のまま）。
struct NoDetails;

impl Analyzer for NoDetails {
    fn tokenize(&self, _text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        Ok(Vec::new())
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        Ok(text.to_string())
    }

    fn tokenize_with_oov(&self, _text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        Ok(Vec::new())
    }
}

const TYPED: &str = "メールそ送った";
const INTENDED: &str = "メールを送った";

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn filtered(base: &str, edits: Vec<nogoji_core::KeptEdit>) -> Stage2Outcome {
    let text = apply_edits(base, &as_edits(&edits)).expect("当てる");
    Stage2Outcome {
        status: Stage2Status::Filtered,
        text,
        kept: edits,
        reverted: Vec::new(),
    }
}

fn run<A: Analyzer>(
    base: &str,
    outcome: Stage2Outcome,
    protected: &[Span],
    analyzer: &A,
    scorer: &mut FakeScorer,
) -> (Stage2Outcome, IntentFixOutput) {
    apply_intent_fix(base, outcome, protected, analyzer, scorer, &never()).expect("直す")
}

fn mail_scorer() -> FakeScorer {
    FakeScorer::new(&[(INTENDED, -10.0), (TYPED, -30.0)])
}

#[test]
fn intent_fix_fixes_one_typo_on_each_of_two_lines_at_the_right_offsets() {
    let base = format!("{TYPED}\n{TYPED}");
    let analyzer = TableAnalyzer::default().with_mail(&[], &[]);
    let mut scorer = mail_scorer();
    let (outcome, output) = run(&base, filtered(&base, Vec::new()), &[], &analyzer, &mut scorer);
    assert_eq!(outcome.text, format!("{INTENDED}\n{INTENDED}"));
    assert_eq!(outcome.kept, vec![kept(3, 4, "そ", "を"), kept(11, 12, "そ", "を")]);
    let starts: Vec<usize> = output.proposals.iter().map(|p| p.proposal.start).collect();
    assert_eq!((starts, output.chosen), (vec![3, 11], vec![0, 1]));
    // 同じ行は1回だけ採点する
    assert_eq!(scorer.calls.len(), 2);
}

#[test]
fn intent_fix_replaces_the_overlapping_stage2_edit_and_keeps_the_others() {
    let base = "メールそ送ったよね";
    let analyzer = TableAnalyzer::default().with_mail(&[], &[("よね", "助詞", "終助詞", false)]);
    let outcome = filtered(base, vec![kept(3, 5, "そ送", "送"), kept(7, 9, "よね", "ね")]);
    let mut scorer = FakeScorer::new(&[
        ("メールを送ったね", -10.0),
        ("メールそ送ったね", -30.0),
        ("メール送ったね", -12.0),
    ]);
    let (outcome, output) = run(base, outcome, &[], &analyzer, &mut scorer);
    assert_eq!(output.chosen, vec![0]);
    assert_eq!(outcome.text, "メールを送ったね");
    assert_eq!(outcome.kept, vec![kept(3, 4, "そ", "を"), kept(7, 9, "よね", "ね")]);
    assert_eq!(
        apply_edits(base, &as_edits(&outcome.kept)).expect("当てる"),
        outcome.text
    );
    let reverted: Vec<_> = outcome.reverted.iter().map(|r| (r.start, r.end, r.reason)).collect();
    assert_eq!(reverted, vec![(3, 5, RevertReason::ReplacedByIntentFix)]);
}

#[test]
fn intent_fix_on_two_lines_with_stage2_edits_keeps_offsets_and_the_invariant() {
    // 2行目の段階2 の変更（行の始まり 10 の分ずれる）と、2つの行の直し・戻しが同時にある形
    let base = "メールそ送ったよね\nメールそ送ったよね";
    let analyzer = TableAnalyzer::default().with_mail(&[], &[("よね", "助詞", "終助詞", false)]);
    let outcome = filtered(
        base,
        vec![
            kept(3, 5, "そ送", "送"),
            kept(7, 9, "よね", "ね"),
            kept(13, 15, "そ送", "送"),
            kept(17, 19, "よね", "ね"),
        ],
    );
    let mut scorer = FakeScorer::new(&[
        ("メールを送ったね", -10.0),
        ("メールそ送ったね", -30.0),
        ("メール送ったね", -12.0),
    ]);
    let (outcome, output) = run(base, outcome, &[], &analyzer, &mut scorer);
    assert_eq!(output.chosen.len(), 2);
    assert_eq!(outcome.text, "メールを送ったね\nメールを送ったね");
    assert_eq!(
        outcome.kept,
        vec![
            kept(3, 4, "そ", "を"),
            kept(7, 9, "よね", "ね"),
            kept(13, 14, "そ", "を"),
            kept(17, 19, "よね", "ね"),
        ]
    );
    assert_eq!(
        apply_edits(base, &as_edits(&outcome.kept)).expect("当てる"),
        outcome.text
    );
    let replaced = RevertReason::ReplacedByIntentFix;
    let reverted: Vec<_> = outcome.reverted.iter().map(|r| (r.start, r.end, r.reason)).collect();
    assert_eq!(reverted, vec![(3, 5, replaced), (13, 15, replaced)]);
    // 2つの行は同じ3つの行で採点する（同じ行は1回だけ採点する）
    assert_eq!(scorer.calls.len(), 3);
}

#[test]
fn intent_fix_skips_a_line_with_too_many_proposals_without_scoring() {
    // 辞書にない片仮名の語1つだけの行: 候補がすべて辞書の語になる（偽の解析器）ので、直す所が上限を超える
    let analyzer = TableAnalyzer::default().with(&[("プリンチ", "名詞", "普通名詞", true)]);
    let mut scorer = FakeScorer::default();
    let (outcome, output) = run(
        "プリンチ",
        filtered("プリンチ", Vec::new()),
        &[],
        &analyzer,
        &mut scorer,
    );
    assert!(output.proposals.len() > MAX_PROPOSALS);
    assert!(output.proposals.iter().all(|p| p.lp_cand.is_none()));
    let skip = LineSkip {
        line: 0,
        reason: LineSkipReason::TooMany,
    };
    assert_eq!((output.line_skips, output.chosen), (vec![skip], vec![]));
    assert!(scorer.calls.is_empty());
    assert_eq!(outcome.text, "プリンチ");
    let json = serde_json::to_value(skip).expect("書く");
    assert_eq!(json["reason"], "too_many");
}

#[test]
fn intent_fix_counts_unexpected_score_failures_and_does_not_apply_them() {
    let analyzer = TableAnalyzer::default().with_mail(&[], &[]);
    let mut failing = mail_scorer();
    failing.failing.push(INTENDED.to_string());
    let (outcome, output) = run(TYPED, filtered(TYPED, Vec::new()), &[], &analyzer, &mut failing);
    assert_eq!((outcome.text.as_str(), output.failed_scores), (TYPED, 1));
    assert!(output.chosen.is_empty());
    // 想定内の失敗（空の行・長すぎる行）は数えない
    let mut unknown = FakeScorer::new(&[(TYPED, -30.0)]);
    let (_, output) = run(TYPED, filtered(TYPED, Vec::new()), &[], &analyzer, &mut unknown);
    assert_eq!((output.failed_scores, output.chosen.len()), (0, 0));
    assert_eq!(serde_json::to_value(&output).expect("書く")["failed_scores"], 0);
}

#[test]
fn intent_fix_does_not_touch_a_url_inline_code_or_a_romaji_window() {
    let mut scorer = FakeScorer::default();
    // URL の中の片仮名
    let url = "https://example.com/プリンチ を見た";
    let analyzer = TableAnalyzer::default().with(&[
        ("https://example.com/", "名詞", "普通名詞", false),
        ("プリンチ", "名詞", "普通名詞", true),
        (" を見た", "補助記号", "空白", false),
    ]);
    let (outcome, output) = run(url, filtered(url, Vec::new()), &[], &analyzer, &mut scorer);
    assert!(!output.proposals.is_empty() && output.line_skips.is_empty());
    assert!(output.proposals.iter().all(|p| p.blocked == Some(Blocked::Protected)));
    assert_eq!(outcome.text, url);
    // インラインコードの中の助詞
    let before = [("例", "名詞", "普通名詞", false), (": `", "補助記号", "一般", false)];
    let after = [
        ("` ", "補助記号", "一般", false),
        ("と", "助詞", "格助詞", false),
        ("書く", "動詞", "一般", false),
    ];
    let code = "例: `メールそ送った` と書く";
    let analyzer = TableAnalyzer::default().with_mail(&before, &after);
    let (outcome, output) = run(code, filtered(code, Vec::new()), &[], &analyzer, &mut scorer);
    assert_eq!(output.proposals.len(), 1);
    assert_eq!(output.proposals[0].blocked, Some(Blocked::Protected));
    assert_eq!(outcome.text, code);
    // romaji 段階が直した窓
    let analyzer = TableAnalyzer::default().with_mail(&[], &[]);
    let (outcome, output) = run(
        TYPED,
        filtered(TYPED, Vec::new()),
        &[Span::new(3, 4)],
        &analyzer,
        &mut scorer,
    );
    assert_eq!(output.proposals[0].blocked, Some(Blocked::Protected));
    assert_eq!(outcome.text, TYPED);
    assert!(scorer.calls.is_empty());
}

#[test]
fn intent_fix_stops_during_detection_when_cancelled() {
    let cancel = AtomicBool::new(false);
    let mut analyzer = TableAnalyzer::default().with_mail(&[], &[]);
    analyzer.cancel_on_call = Some(&cancel);
    let mut scorer = mail_scorer();
    let result = apply_intent_fix(TYPED, filtered(TYPED, Vec::new()), &[], &analyzer, &mut scorer, &cancel);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    assert!(scorer.calls.is_empty());
}

#[test]
fn intent_fix_skips_lines_it_cannot_look_at() {
    let mut scorer = FakeScorer::default();
    // 行に収まらない変更（改行を消す）が触れる2つの行
    let base = format!("{TYPED}\n{TYPED}");
    let joined = filtered(&base, vec![kept(6, 9, "た\nメ", "たメ")]);
    let analyzer = TableAnalyzer::default().with_mail(&[], &[]);
    let (_, output) = run(&base, joined, &[], &analyzer, &mut scorer);
    let reasons: Vec<_> = output.line_skips.iter().map(|s| (s.line, s.reason)).collect();
    let unscorable = LineSkipReason::UnscorableLine;
    assert_eq!(reasons, vec![(0, unscorable), (1, unscorable)]);
    // 解析の失敗は、その行だけ飛ばす
    let failing = TableAnalyzer {
        failing: Some(TYPED.to_string()),
        ..TableAnalyzer::default()
    };
    let (_, output) = run(TYPED, filtered(TYPED, Vec::new()), &[], &failing, &mut scorer);
    assert_eq!(output.line_skips[0].reason, LineSkipReason::AnalysisError);
    assert_eq!(output.skipped, None);
    assert!(scorer.calls.is_empty());
}

#[test]
fn intent_fix_skips_the_whole_text_when_it_cannot_run() {
    let mut scorer = FakeScorer::default();
    for status in [Stage2Status::Empty, Stage2Status::Wrapped] {
        let outcome = Stage2Outcome {
            status,
            text: String::new(),
            kept: Vec::new(),
            reverted: Vec::new(),
        };
        let (after, output) = run(TYPED, outcome.clone(), &[], &NoDetails, &mut scorer);
        assert_eq!((output.skipped, after), (Some(IntentFixSkip::NotFiltered), outcome));
    }
    let mut broken = filtered(TYPED, vec![kept(0, 1, "メ", "め")]);
    broken.text = "違う文".to_string();
    let (_, output) = run(TYPED, broken, &[], &NoDetails, &mut scorer);
    assert_eq!(output.skipped, Some(IntentFixSkip::Inconsistent));
    let (_, output) = run(TYPED, filtered(TYPED, Vec::new()), &[], &NoDetails, &mut scorer);
    assert_eq!(output.skipped, Some(IntentFixSkip::NotImplemented));
    assert_eq!(
        serde_json::to_value(&output).expect("書く")["skipped"],
        "not_implemented"
    );
    assert!(scorer.calls.is_empty());
}
