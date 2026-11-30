//! 段階2 が書き換えた行のうち、段階2 のモデルの採点で上げ幅が小さい行を元に戻す（Rust だけの処理。Python に対応するものはない）。
//! 段階の順（絞り込み → romaji の窓 → 漢字を足す変更 → 半分だけ残った書き換え → 漢字の削除 → 採点）と、アプリの経路（`Pipeline::proofread`）を偽物のモデルで確かめる。
//! 文はすべてこの試験のために作ったもの。

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use common::{FakeAnalyzer, FakeGenerator, FakeZenz};
use nogoji_core::{RevertReason, Span};
use nogoji_model::pipeline::{finish_scored, Pipeline};
use nogoji_model::q_format::PromptPart;
use nogoji_model::romaji::RomajiSettings;
use nogoji_model::romaji_full::{LineScore, LineScorer};
use nogoji_model::score_gate::ScoreGateStats;
use nogoji_model::{Generation, ModelError, Stage1Settings, TextGenerator};

/// 決めた行だけに点数を返す採点。知らない行は試験の失敗にする（どの行を採点したかを確かめるため）。
struct TableScorer {
    scores: HashMap<String, f64>,
    calls: usize,
}

impl TableScorer {
    fn new(scores: &[(&str, f64)]) -> Self {
        Self {
            scores: scores.iter().map(|(line, score)| (line.to_string(), *score)).collect(),
            calls: 0,
        }
    }
}

impl LineScorer for TableScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.calls += 1;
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

/// 偽の段階2 に、採点を足したもの（`QModel` と同じく、生成と採点を1つのモデルが持つ）。
struct ScoringGenerator<F: FnMut(&str) -> String> {
    inner: FakeGenerator<F>,
    scorer: TableScorer,
}

impl<F: FnMut(&str) -> String> TextGenerator for ScoringGenerator<F> {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        self.inner.count_tokens(text)
    }

    fn generate(
        &mut self,
        prompt: &[PromptPart],
        max_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Generation, ModelError> {
        self.inner.generate(prompt, max_tokens, cancel)
    }

    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        Some(&mut self.scorer)
    }
}

const BASE: &str = "駅まで歩いて行く。";
const WRONG: &str = "駅まで歩きて行く。";

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn romaji_off<G: TextGenerator>(generator: G) -> Pipeline<FakeZenz, FakeAnalyzer, G> {
    let mut pipeline = Pipeline::new(
        FakeZenz::default(),
        FakeAnalyzer::new(&[]),
        Some(generator),
        Stage1Settings::default(),
    );
    pipeline.set_romaji_settings(RomajiSettings { enabled: false });
    pipeline
}

#[test]
fn the_app_path_reverts_a_low_gain_stage2_edit_even_with_romaji_off() {
    let generator = ScoringGenerator {
        inner: FakeGenerator::new(|line: &str| line.replace("歩いて", "歩きて")),
        scorer: TableScorer::new(&[(WRONG, -30.0), (BASE, -29.5)]),
    };
    let mut pipeline = romaji_off(generator);
    let result = pipeline.proofread(BASE, &never()).expect("校閲");
    assert_eq!(result.stage2.as_ref().map(|s| s.text.as_str()), Some(WRONG));
    assert_eq!(result.final_text, BASE);
    let reasons: Vec<RevertReason> = result.reverted().iter().map(|r| r.reason).collect();
    assert_eq!(reasons, vec![RevertReason::LowScoreGain]);
    assert_eq!(
        result.score_gate,
        Some(ScoreGateStats {
            scored_lines: 1,
            reverted_lines: 1,
            unscored_lines: 0,
            failed_scores: 0,
            score_calls: 2,
        })
    );
    assert!(result.timings.score_gate_ms.is_some());
}

#[test]
fn the_app_path_puts_back_kanji_that_stage2_added_before_the_gate() {
    // アプリの経路（stage2_onward）でも、仮名を漢字にした変更は採点の前に戻る（採点したら失敗する）
    let base = "金額であっているか";
    let generator = ScoringGenerator {
        inner: FakeGenerator::new(|line: &str| line.replace("であって", "で合って")),
        scorer: TableScorer::new(&[]),
    };
    let mut pipeline = romaji_off(generator);
    let result = pipeline.proofread(base, &never()).expect("校閲");
    assert_eq!(
        result.stage2.as_ref().map(|s| s.text.as_str()),
        Some("金額で合っているか")
    );
    assert_eq!(result.final_text, base);
    let reasons: Vec<RevertReason> = result.reverted().iter().map(|r| r.reason).collect();
    assert_eq!(reasons, vec![RevertReason::KanjiAdded]);
    assert_eq!(result.score_gate.map(|s| s.score_calls), Some(0));
}

#[test]
fn the_app_path_keeps_a_high_gain_stage2_edit() {
    let fixed = "今日は晴れです。";
    let generator = ScoringGenerator {
        inner: FakeGenerator::new(|line: &str| line.replace("わ", "は")),
        scorer: TableScorer::new(&[(fixed, -20.0), ("今日わ晴れです。", -30.0)]),
    };
    let mut pipeline = romaji_off(generator);
    let result = pipeline.proofread("今日わ晴れです。", &never()).expect("校閲");
    assert_eq!(result.final_text, fixed);
    assert!(result.reverted().is_empty());
}

#[test]
fn without_a_scorer_the_stage2_edit_is_kept_and_no_gate_runs() {
    let mut pipeline = romaji_off(FakeGenerator::new(|line: &str| line.replace("歩いて", "歩きて")));
    let result = pipeline.proofread(BASE, &never()).expect("校閲");
    assert_eq!(result.final_text, WRONG);
    assert_eq!(result.score_gate, None);
    assert_eq!(result.timings.score_gate_ms, None);
}

#[test]
fn only_edits_still_kept_after_the_romaji_window_and_kanji_deletion_steps_are_scored() {
    // 「わ→は」は romaji の窓に接するので RomajiFixed で戻り、「議」の削除は KanjiDeleted で戻る。
    // 採点するのは残った「い→き」の行だけ（ほかの変更を当てた行は決めていないので、採点したら失敗する）
    let base = "今日わ会議室まで歩いて行く。";
    let stage2 = "今日は会室まで歩きて行く。";
    let mut scorer = TableScorer::new(&[(base, -30.0), ("今日わ会議室まで歩きて行く。", -31.0)]);
    let finished = finish_scored(base, stage2, &[Span::new(0, 2)], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, base);
    let reasons: Vec<RevertReason> = finished.outcome.reverted.iter().map(|r| r.reason).collect();
    assert_eq!(
        reasons,
        vec![
            RevertReason::RomajiFixed,
            RevertReason::KanjiDeleted,
            RevertReason::LowScoreGain
        ]
    );
    assert_eq!(scorer.calls, 2);
}

#[test]
fn finish_scored_without_a_scorer_is_the_same_as_finish_protecting() {
    let finished = finish_scored(BASE, WRONG, &[], None, &never()).expect("絞り込み");
    let (outcome, final_text) = nogoji_model::pipeline::finish_protecting(BASE, WRONG, &[]).expect("絞り込み");
    assert_eq!((finished.outcome, finished.final_text), (outcome, final_text));
    assert_eq!(finished.score_gate, None);
}

#[test]
fn a_kanji_insert_and_a_kanji_deletion_are_put_back_before_the_gate() {
    // 2行目の漢字を足す変更（新）は、採点の前に KanjiAdded で戻る。すると1行目の漢字の削除（議）を守るものがないので、
    // KanjiDeleted で戻る。残った変更はないので、採点は呼ばない（どの行も決めていないので、採点したら失敗する）
    let base = "会議室で使う。\n今日わ晴れ。";
    let stage2 = "会室で使う。\n今日わ新晴れ。";
    let mut scorer = TableScorer::new(&[]);
    let finished = finish_scored(base, stage2, &[], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, base);
    let reasons: Vec<RevertReason> = finished.outcome.reverted.iter().map(|r| r.reason).collect();
    assert_eq!(reasons, vec![RevertReason::KanjiDeleted, RevertReason::KanjiAdded]);
    assert!(finished.outcome.kept.is_empty());
    assert_eq!(scorer.calls, 0);
}

#[test]
fn finish_stage2_uses_the_stage2_models_scorer() {
    let generator = ScoringGenerator {
        inner: FakeGenerator::new(|line: &str| line.to_string()),
        scorer: TableScorer::new(&[(WRONG, -30.0), (BASE, -29.5)]),
    };
    let mut pipeline = romaji_off(generator);
    let finished = pipeline.finish_stage2(BASE, WRONG, &never()).expect("絞り込み");
    assert_eq!(finished.final_text, BASE);
    assert_eq!(finished.score_gate.map(|s| s.scored_lines), Some(1));
}

#[test]
fn the_app_path_and_finish_stage2_give_the_same_outcome() {
    // run_dataset の filtered の行（finish_stage2）が、アプリの経路（proofread）とずれないこと
    let text = "今日わ晴れ。\n駅まで歩いて行く。";
    let respond = |line: &str| line.replace("わ", "は").replace("歩いて", "歩きて");
    let scores = [
        ("今日は晴れ。", -10.0),
        ("今日わ晴れ。", -20.0),
        ("駅まで歩きて行く。", -30.0),
        ("駅まで歩いて行く。", -29.0),
    ];
    let mut pipeline = romaji_off(ScoringGenerator {
        inner: FakeGenerator::new(respond),
        scorer: TableScorer::new(&scores),
    });
    let result = pipeline.proofread(text, &never()).expect("校閲");
    let stage2_text = result.stage2.as_ref().expect("段階2").text.clone();
    let finished = pipeline
        .finish_stage2(result.stage2_input(), &stage2_text, &never())
        .expect("絞り込み");
    assert_eq!(result.outcome.as_ref(), Some(&finished.outcome));
    assert_eq!(result.final_text, finished.final_text);
    assert_eq!(result.score_gate, finished.score_gate);
    assert_eq!(result.final_text, "今日は晴れ。\n駅まで歩いて行く。");
}

#[test]
fn the_gate_scores_only_the_line_left_after_the_kanji_steps() {
    // 1行目: 漢字の削除だけ、2行目: 漢字の挿入、3行目: 上げ幅の小さい仮名の変更。
    // 1行目と2行目は採点の前に戻る（KanjiDeleted・KanjiAdded）。採点するのは3行目だけで、3行目も戻る
    let base = "会議室で使う。\n今日わ晴れ。\n駅まで歩いて行く。";
    let stage2 = "会室で使う。\n今日わ新晴れ。\n駅まで歩きて行く。";
    let mut scorer = TableScorer::new(&[("駅まで歩きて行く。", -30.0), ("駅まで歩いて行く。", -29.0)]);
    let finished = finish_scored(base, stage2, &[], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, base);
    let reasons: Vec<RevertReason> = finished.outcome.reverted.iter().map(|r| r.reason).collect();
    assert_eq!(
        reasons,
        vec![
            RevertReason::KanjiDeleted,
            RevertReason::KanjiAdded,
            RevertReason::LowScoreGain
        ]
    );
    assert_eq!(scorer.calls, 2);
}

#[test]
fn an_insert_at_the_end_of_a_line_is_scored_on_that_line() {
    // 行末への挿入（位置 = 行の終わり）。2行目は改行のない最後の行
    let base = "今日は晴れ\n駅まで行く";
    let stage2 = "今日は晴れ。\n駅まで行く。";
    let mut scorer = TableScorer::new(&[
        ("今日は晴れ。", -10.0),
        ("今日は晴れ", -12.5),
        ("駅まで行く。", -10.0),
        ("駅まで行く", -11.0),
    ]);
    let finished = finish_scored(base, stage2, &[], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, "今日は晴れ。\n駅まで行く");
    let gate = finished.score_gate.expect("採点した");
    assert_eq!((gate.scored_lines, gate.reverted_lines), (2, 1));
}

#[test]
fn a_line_left_mixed_by_the_kanji_steps_is_scored_as_it_is() {
    // わかっていて残している動き（README）: 1行目の漢字の削除（議）は戻り、「わ→は」は残るので、1行目は元の行とも
    // 段階2 の行とも違う。採点はその行（「会議室は広い。」）で上げ幅を測る。2行目の漢字の挿入（新）は採点の前に戻る
    let base = "会議室わ広い。\n今日わ晴れ。";
    let stage2 = "会室は広い。\n今日わ新晴れ。";
    let mut scorer = TableScorer::new(&[("会議室は広い。", -10.0), ("会議室わ広い。", -20.0)]);
    let finished = finish_scored(base, stage2, &[], Some(&mut scorer), &never()).expect("絞り込み");
    assert_eq!(finished.final_text, "会議室は広い。\n今日わ晴れ。");
    let reasons: Vec<RevertReason> = finished.outcome.reverted.iter().map(|r| r.reason).collect();
    assert_eq!(reasons, vec![RevertReason::KanjiDeleted, RevertReason::KanjiAdded]);
    // 採点するのは1行目の、全部当てた行と元の行だけ
    assert_eq!(scorer.calls, 2);
}
