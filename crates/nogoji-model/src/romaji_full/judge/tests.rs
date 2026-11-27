//! 判定役の試験（Python の eval/tests/test_romaji_full_judge.py と同じ例。例文はその試験のために作ったもの）。

use super::*;
use crate::romaji_full::judge_apply::apply_records;

fn record(start: usize, end: usize, chosen: &str) -> RunRecord {
    RunRecord {
        chosen: Some(chosen.to_string()),
        orig_start: start,
        orig_end: end,
        ..RunRecord::new(String::new())
    }
}

/// 表に書いた行はその値、ほかは 0。`fail` の行は失敗する。呼ばれた行を残す。
#[derive(Default)]
struct FakeScorer {
    table: HashMap<String, f64>,
    fail: Vec<String>,
    calls: Vec<String>,
}

impl FakeScorer {
    fn new(table: &[(&str, f64)]) -> Self {
        Self {
            table: table.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            ..Self::default()
        }
    }
}

impl LineScorer for FakeScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.calls.push(line.to_string());
        if self.fail.iter().any(|f| f == line) {
            return Err(ModelError::EmptyPrompt);
        }
        let chars = line.chars().count();
        Ok(LineScore {
            log_prob: self.table.get(line).copied().unwrap_or(0.0),
            tokens: (chars / 2).max(1),
            chars,
            end_log_prob: 0.0,
        })
    }
}

const SOURCE: &str = "kyouha ame. ashita hare";

fn records() -> Vec<RunRecord> {
    vec![record(0, 6, "今日は"), record(12, 18, "明日"), record(19, 23, "晴れ")]
}

fn judge(text: &str, records: &[RunRecord], scorer: &mut FakeScorer) -> Vec<RunRecord> {
    let never = AtomicBool::new(false);
    judge_records(text, records, scorer, &JudgeRule::default(), Mode::default(), &never)
        .expect("取り消していない")
        .records
}

fn verdict(record: &RunRecord) -> Verdict {
    record.judge.expect("判定がある").verdict
}

#[test]
fn only_the_bad_run_is_vetoed_and_reverted() {
    let mut scorer = FakeScorer::new(&[
        ("今日は ame. 明日 晴れ", -100.0),
        ("今日は ame. ashita 晴れ", -60.0),
        ("kyouha ame. 明日 晴れ", -101.0),
        ("今日は ame. 明日 hare", -101.5),
    ]);
    let adjusted = judge(SOURCE, &records(), &mut scorer);
    assert_eq!(
        apply_records(SOURCE, &adjusted),
        Ok("今日は ame. ashita 晴れ".to_string())
    );
    assert_eq!(adjusted[1].chosen, None);
    assert_eq!(adjusted[1].reason.as_deref(), Some(VETO_REASON));
    let expected = JudgeRecord {
        before: Some(-60.0),
        after: Some(-100.0),
        diff: Some(-40.0),
        verdict: Verdict::Veto,
    };
    assert_eq!(adjusted[1].judge, Some(expected));
    assert_eq!(verdict(&adjusted[0]), Verdict::Keep);
    assert_eq!(verdict(&adjusted[2]), Verdict::Keep);
    assert_eq!(scorer.calls.len(), 1 + 3); // 全部当てた行 + 並びごとに戻した行
}

#[test]
fn delta_two_is_the_default_and_strict() {
    for (after, expected) in [(-11.9, Verdict::Keep), (-12.0, Verdict::Keep), (-12.1, Verdict::Veto)] {
        let mut scorer = FakeScorer::new(&[("kyouha", -10.0), ("今日は", after)]);
        assert_eq!(
            verdict(&judge("kyouha", &[record(0, 6, "今日は")], &mut scorer)[0]),
            expected
        );
    }
}

#[test]
fn a_line_that_cannot_be_scored_keeps_the_conversion() {
    let mut scorer = FakeScorer {
        fail: vec!["今日は".to_string()],
        ..FakeScorer::default()
    };
    let adjusted = judge("kyouha", &[record(0, 6, "今日は")], &mut scorer);
    assert_eq!(adjusted[0].chosen.as_deref(), Some("今日は"));
    let expected = JudgeRecord {
        before: Some(0.0),
        after: None,
        diff: None,
        verdict: Verdict::Unscored,
    };
    assert_eq!(adjusted[0].judge, Some(expected));
}

#[test]
fn empty_lines_are_not_scored_but_full_width_spaces_are() {
    let mut scorer = FakeScorer::default();
    let adjusted = judge("x\n ", &[record(0, 1, "")], &mut scorer);
    assert_eq!(scorer.calls, ["x"]);
    assert_eq!(verdict(&adjusted[0]), Verdict::Unscored);
    let mut scorer = FakeScorer::default();
    judge("\u{3000}kyouha", &[record(1, 7, "今日は")], &mut scorer);
    assert_eq!(scorer.calls.len(), 2);
}

#[test]
fn records_that_do_not_fit_pass_through_without_scoring() {
    let broken = vec![record(0, 2, "x"), record(1, 3, "y")];
    let mut scorer = FakeScorer::default();
    assert_eq!(judge("abc", &broken, &mut scorer), broken);
    assert!(scorer.calls.is_empty());
}

#[test]
fn a_guard_is_released_when_its_line_has_no_other_conversion() {
    let guard = RunRecord {
        guard: Some(true),
        ..record(6, 8, "と")
    };
    let records = [guard, record(9, 15, "分かる")];
    let mut scorer = FakeScorer::new(&[
        ("Tokyo と 分かる", -50.0),
        ("Tokyo と wakaru", -10.0),
        ("Tokyo to 分かる", -51.0),
    ]);
    let adjusted = judge("Tokyo to wakaru", &records, &mut scorer);
    assert_eq!(adjusted[1].reason.as_deref(), Some(VETO_REASON));
    assert_eq!(verdict(&adjusted[0]), Verdict::Released);
    assert_eq!(adjusted[0].judge.and_then(|j| j.diff), Some(1.0));
    assert_eq!(adjusted[0].reason.as_deref(), Some(GUARD_REASON));
    assert_eq!(
        apply_records("Tokyo to wakaru", &adjusted),
        Ok("Tokyo to wakaru".to_string())
    );
}

#[test]
fn cancellation_stops_the_judge() {
    let cancelled = AtomicBool::new(true);
    let mut scorer = FakeScorer::default();
    let found = judge_records(
        SOURCE,
        &records(),
        &mut scorer,
        &JudgeRule::default(),
        Mode::default(),
        &cancelled,
    );
    assert!(matches!(found, Err(RomajiFullError::Cancelled)));
    assert!(scorer.calls.is_empty());
}

#[test]
fn the_judged_output_protects_only_the_remaining_runs() {
    let fixed = RomajiFullOutput {
        text: "今日は ame. 明日 晴れ".to_string(),
        records: records(),
    };
    let mut scorer = FakeScorer::new(&[("今日は ame. 明日 晴れ", -100.0), ("今日は ame. ashita 晴れ", -60.0)]);
    let found = judge_output(SOURCE, &fixed, &mut scorer, &AtomicBool::new(false)).expect("判定");
    // 全部当てた行が低いので、どの並びも戻す（表にない行は 0）
    assert_eq!(found.output.text, SOURCE);
    assert!(found.windows.is_empty());
    assert_eq!(VerdictCounts::of(&found.output.records).veto, 3);
    let mut scorer = FakeScorer::new(&[
        ("今日は ame. 明日 晴れ", -100.0),
        ("今日は ame. ashita 晴れ", -60.0),
        ("kyouha ame. 明日 晴れ", -100.0),
        ("今日は ame. 明日 hare", -100.0),
    ]);
    let found = judge_output(SOURCE, &fixed, &mut scorer, &AtomicBool::new(false)).expect("判定");
    assert_eq!(found.output.text, "今日は ame. ashita 晴れ");
    assert_eq!(found.windows, [Span::new(0, 3), Span::new(16, 18)]);
}

/// 1行に1つずつ並び（行頭の k → カ）がある文。`lines` は行の文字列（どれも k で始まる）。
fn one_run_per_line(lines: &[String]) -> (String, Vec<RunRecord>) {
    let mut records = Vec::new();
    let mut start = 0;
    for line in lines {
        records.push(record(start, start + 1, "カ"));
        start += line.chars().count() + 1;
    }
    (lines.join("\n"), records)
}

fn numbered_lines(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|i| format!("k{i:02}")).collect()
}

fn judged(text: &str, records: &[RunRecord], scorer: &mut FakeScorer) -> Judged {
    let never = AtomicBool::new(false);
    judge_records(text, records, scorer, &JudgeRule::default(), Mode::default(), &never).expect("取り消していない")
}

const NO_SCORE: JudgeRecord = JudgeRecord {
    before: None,
    after: None,
    diff: None,
    verdict: Verdict::Unscored,
};

#[test]
fn a_text_longer_than_the_limit_is_not_judged() {
    let records = [record(0, 6, "今日は")];
    let at_limit = format!("kyouha {}", "a".repeat(MAX_JUDGE_CHARS - 7));
    assert_eq!(at_limit.chars().count(), MAX_JUDGE_CHARS);
    let mut scorer = FakeScorer::default();
    let found = judged(&at_limit, &records, &mut scorer);
    assert_eq!((found.calls, verdict(&found.records[0])), (2, Verdict::Keep));
    // 1字でも長ければ判定しない（記録はそのまま、出力は fixer の出力）
    let over = format!("{at_limit}a");
    let mut scorer = FakeScorer::default();
    let found = judged(&over, &records, &mut scorer);
    assert_eq!((found.calls, found.records.as_slice()), (0, records.as_slice()));
    assert!(scorer.calls.is_empty());
}

#[test]
fn runs_after_the_call_limit_are_kept_unscored() {
    let (text, records) = one_run_per_line(&numbered_lines(0..20));
    let mut scorer = FakeScorer::default();
    let found = judged(&text, &records, &mut scorer);
    // 1並び 2 回の呼び出し。16 並びで上限に届き、17 並び目から点数なし（変換は残す）
    assert_eq!((found.calls, scorer.calls.len()), (MAX_JUDGE_CALLS, MAX_JUDGE_CALLS));
    for (index, judged) in found.records.iter().enumerate() {
        let expected = if index < 16 { Verdict::Keep } else { Verdict::Unscored };
        assert_eq!(verdict(judged), expected, "{index}");
        assert_eq!(judged.chosen.as_deref(), Some("カ"));
    }
    assert_eq!(found.records[16].judge, Some(NO_SCORE));
}

#[test]
fn the_cut_keeps_the_side_scored_before_it_and_later_cached_lines_stay_unscored() {
    // 行0 は2つの並びで3回、行1〜14 で 28 回。行15 の before が 32 回目で、after から先は呼ばない
    let mut lines = vec!["ab".to_string()];
    lines.extend(numbered_lines(1..16));
    lines.push("k01".to_string()); // 行1 と同じ行（覚えた行でも、切った後は点数なし）
    let (text, mut records) = one_run_per_line(&lines[1..]);
    for r in &mut records {
        r.orig_start += 3;
        r.orig_end += 3;
    }
    let text = format!("ab\n{text}");
    records.splice(0..0, [record(0, 1, "ア"), record(1, 2, "イ")]);
    let mut scorer = FakeScorer::default();
    let found = judged(&text, &records, &mut scorer);
    assert_eq!(found.calls, MAX_JUDGE_CALLS);
    assert_eq!(verdict(&found.records[15]), Verdict::Keep);
    let cut = JudgeRecord {
        before: Some(0.0),
        ..NO_SCORE
    };
    assert_eq!(found.records[16].judge, Some(cut));
    assert_eq!(found.records[17].judge, Some(NO_SCORE));
}

fn judged_output(text: &str, records: Vec<RunRecord>, scorer: &mut FakeScorer) -> JudgedOutput {
    let fixed = RomajiFullOutput {
        text: text.to_string(),
        records,
    };
    judge_output(text, &fixed, scorer, &AtomicBool::new(false)).expect("判定")
}

#[test]
fn the_judge_counts_as_run_only_when_it_scored_or_judged_a_record() {
    let mut scorer = FakeScorer::default();
    assert!(judged_output("kyouha", vec![record(0, 6, "今日は")], &mut scorer).judged());
    // 空の行の並び: 呼び出しは 0 回でも、記録に judge が付く
    let mut scorer = FakeScorer::default();
    let blank_only = judged_output(" ", vec![record(0, 1, " ")], &mut scorer);
    assert_eq!((blank_only.calls, blank_only.judged()), (0, true));
    // 並びがない・長すぎる・記録が文と合わない: 判定役は通っていない
    assert!(!judged_output("kyouha", Vec::new(), &mut scorer).judged());
    let over = format!("kyouha {}", "a".repeat(MAX_JUDGE_CHARS - 6));
    assert!(!judged_output(&over, vec![record(0, 6, "今日は")], &mut scorer).judged());
    let broken = vec![record(0, 2, "x"), record(1, 3, "y")];
    assert!(!judged_output("abc", broken, &mut scorer).judged());
    assert!(scorer.calls.is_empty());
}

#[test]
fn failed_scoring_calls_count_toward_the_call_limit() {
    let lines = numbered_lines(0..20);
    let (text, records) = one_run_per_line(&lines);
    // 並び 0〜7 は、before（kNN）と after（カNN）の両方の採点が失敗する
    let fail = lines[..8]
        .iter()
        .flat_map(|line| [line.clone(), line.replacen('k', "カ", 1)])
        .collect();
    let mut scorer = FakeScorer {
        fail,
        ..FakeScorer::default()
    };
    let found = judged(&text, &records, &mut scorer);
    // 失敗した 16 回も数えるので、並び 15 で 32 回に届き、16 から先は呼ばない
    assert_eq!((found.calls, scorer.calls.len()), (MAX_JUDGE_CALLS, MAX_JUDGE_CALLS));
    let called: Vec<String> = lines[..16]
        .iter()
        .flat_map(|line| [line.clone(), line.replacen('k', "カ", 1)])
        .collect();
    assert_eq!(scorer.calls, called);
    for (index, judged) in found.records.iter().enumerate() {
        let expected = if (8..16).contains(&index) {
            Verdict::Keep
        } else {
            Verdict::Unscored
        };
        assert_eq!(verdict(judged), expected, "{index}");
        assert_eq!(judged.chosen.as_deref(), Some("カ"), "{index}");
    }
    assert_eq!(found.records[0].judge, Some(NO_SCORE));
    assert_eq!(found.records[16].judge, Some(NO_SCORE));
}
