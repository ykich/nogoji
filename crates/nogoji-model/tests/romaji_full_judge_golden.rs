//! 判定役（`romaji_full::judge`）を、Python の参照実装の記録（tests/fixtures/romaji_full_judge_golden.json）と比べる。
//!
//! 記録は tools/export_romaji_full_judge_golden.py が書き出す。採点は文字から決まる作り物（`fake_score`。Python と
//! 同じ式）なので、点数・丸め・verdict・出力・呼び出しの数は完全に同じになる。入力の記録は fix・user_fix の例
//! （tests/fixtures/romaji_full_golden.json）と、手で作った記録。

mod golden_full;

use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;

use golden_full::{cases, index, text};
use nogoji_model::romaji_full::judge::{
    judge_records, JudgeRule, LineScore, LineScorer, Mode, Norm, MAX_JUDGE_CALLS, MAX_JUDGE_CHARS,
};
use nogoji_model::romaji_full::judge_apply::apply_records;
use nogoji_model::romaji_full::RunRecord;
use nogoji_model::ModelError;
use serde_json::{json, Value};

const GOLDEN: &str = include_str!("fixtures/romaji_full_judge_golden.json");

fn golden() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| serde_json::from_str(GOLDEN).expect("記録の JSON"))
}

/// Python の `fake_score` と同じ作り物の採点。呼ばれた数を数える。
struct FakeScorer {
    max_chars: usize,
    modulus: u32,
    multiplier: u32,
    bonus: u32,
    divisor: f64,
    calls: usize,
}

impl FakeScorer {
    fn new() -> Self {
        let fake = &golden()["fake"];
        let int = |key: &str| u32::try_from(fake[key].as_u64().expect("整数")).expect("整数");
        Self {
            max_chars: index(&fake["max_chars"]),
            modulus: int("modulus"),
            multiplier: int("multiplier"),
            bonus: int("non_ascii_bonus"),
            divisor: fake["divisor"].as_f64().expect("数"),
            calls: 0,
        }
    }
}

impl LineScorer for FakeScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.calls += 1;
        let chars = line.chars().count();
        if chars > self.max_chars {
            return Err(ModelError::ContextOverflow {
                tokens: chars,
                limit: self.max_chars,
            });
        }
        let weight = |ch: char| {
            (u32::from(ch) * self.multiplier) % self.modulus + if u32::from(ch) > 127 { self.bonus } else { 0 }
        };
        let total: u32 = line.chars().map(weight).sum();
        Ok(LineScore {
            log_prob: -f64::from(total) / self.divisor,
            tokens: (chars / 2).max(1),
            chars,
            end_log_prob: -((chars % 5) as f64) / 2.0,
        })
    }
}

fn opt_text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

/// Python の記録（dict）から、判定役が読む欄だけを持つ記録を作る（ない鍵は既定値）。
fn record_of(value: &Value) -> RunRecord {
    let size = |key: &str| value.get(key).map_or(0, index);
    let absorb = value
        .get("absorb")
        .and_then(Value::as_array)
        .map_or([0, 0], |a| [index(&a[0]), index(&a[1])]);
    RunRecord {
        chosen: value.get("chosen").and_then(opt_text),
        best: value.get("best").and_then(opt_text),
        margin: value.get("margin").and_then(Value::as_f64),
        absorb,
        punct: value.get("punct").and_then(opt_text).unwrap_or_default(),
        punct_before: value.get("punct_before").and_then(opt_text).unwrap_or_default(),
        multi_caps: value.get("multi_caps").and_then(Value::as_bool).unwrap_or(false),
        reason: value.get("reason").and_then(opt_text),
        orig_start: size("orig_start"),
        orig_end: size("orig_end"),
        line: size("line"),
        respell: value.get("respell").and_then(opt_text),
        guard: value.get("guard").and_then(Value::as_bool),
        ..RunRecord::new(value.get("run").and_then(opt_text).unwrap_or_default())
    }
}

fn rule_of(spec: &Value) -> (JudgeRule, Mode) {
    let norm = match text(&spec["norm"]) {
        "total" => Norm::Total,
        "token" => Norm::Token,
        "char" => Norm::Char,
        "total-end" => Norm::TotalEnd,
        other => panic!("知らない norm: {other}"),
    };
    let mode = match text(&spec["mode"]) {
        "leave-one-out" => Mode::LeaveOneOut,
        "isolated" => Mode::Isolated,
        other => panic!("知らない mode: {other}"),
    };
    let delta = spec["delta"].as_f64().expect("delta");
    (JudgeRule { delta, norm }, mode)
}

/// 判定して、Python の記録と同じ形（chosen・reason・judge、出力、呼び出しの数）にする。
fn judged(source: &str, records: &[RunRecord], unjudged: &str, spec: &Value) -> Value {
    let (rule, mode) = rule_of(spec);
    let mut scorer = FakeScorer::new();
    let found = judge_records(source, records, &mut scorer, &rule, mode, &AtomicBool::new(false)).expect("判定");
    let output = apply_records(source, &found.records).unwrap_or_else(|_| unjudged.to_string());
    let records: Vec<Value> = found
        .records
        .iter()
        .map(|r| json!({"chosen": r.chosen, "reason": r.reason, "judge": r.judge}))
        .collect();
    json!({"records": records, "output": output, "calls": scorer.calls})
}

fn assert_case(case: &Value, ours: &Value, context: &str) {
    for key in ["records", "output", "calls"] {
        assert_eq!(ours[key], case[key], "{context}: {key}");
    }
}

#[test]
fn judged_fix_records_match_python() {
    let all = golden()["fix"].as_array().expect("fix");
    assert!(all.len() > 4000, "例が少ない: {}", all.len());
    for case in all {
        let fixed = &cases(text(&case["key"]))[index(&case["index"])];
        let records: Vec<RunRecord> = fixed["records"]
            .as_array()
            .expect("記録")
            .iter()
            .map(record_of)
            .collect();
        let ours = judged(text(&fixed["source"]), &records, text(&fixed["output"]), &case["rule"]);
        assert_case(
            case,
            &ours,
            &format!("{}[{}] {}", case["key"], case["index"], case["rule"]),
        );
    }
}

#[test]
fn judged_synthetic_records_match_python() {
    for case in golden()["synthetic"].as_array().expect("synthetic") {
        let records: Vec<RunRecord> = case["records_in"]
            .as_array()
            .expect("記録")
            .iter()
            .map(record_of)
            .collect();
        let source = text(&case["source"]);
        let ours = judged(source, &records, text(&case["unjudged"]), &case["rule"]);
        assert_case(case, &ours, &format!("{source:?} {}", case["rule"]));
    }
}

#[test]
fn the_golden_covers_every_verdict_and_the_boundary() {
    let summary = &golden()["summary"];
    for verdict in ["keep", "veto", "unscored", "released"] {
        assert!(
            summary["verdicts"][verdict].as_u64() > Some(0),
            "{verdict} がない: {summary}"
        );
    }
    // diff がちょうど −delta の並び（veto にならない境目）
    assert!(summary["diff_at_minus_delta"].as_u64() > Some(0), "{summary}");
    // 記録が文と合わない例（判定を付けずに通す）
    let passed = golden()["synthetic"]
        .as_array()
        .expect("synthetic")
        .iter()
        .filter(|c| c["output"] == "<fixer output>")
        .count();
    assert!(passed > 0);
}

#[test]
fn the_golden_reaches_both_limits() {
    let synthetic = golden()["synthetic"].as_array().expect("synthetic");
    let calls = |c: &&Value| c["calls"].as_u64();
    // 呼び出しの数の上限（契約 10）に届いた例
    let capped = synthetic
        .iter()
        .filter(|c| calls(c) == Some(MAX_JUDGE_CALLS as u64))
        .count();
    assert!(capped >= 2, "{capped}");
    // 字数の上限（契約 9）を超えて判定しなかった例と、ちょうど上限で判定した例
    let chars = |c: &&Value| text(&c["source"]).chars().count();
    let unjudged = |c: &&Value| {
        c["records"]
            .as_array()
            .is_some_and(|r| r.iter().all(|r| r["judge"].is_null()))
    };
    assert!(synthetic
        .iter()
        .any(|c| chars(&c) == MAX_JUDGE_CHARS + 1 && unjudged(&c)));
    assert!(synthetic.iter().any(|c| chars(&c) == MAX_JUDGE_CHARS && !unjudged(&c)));
}
