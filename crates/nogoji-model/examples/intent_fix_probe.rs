//! 意図どおりの直し（`intent_fix`）を、Python の試作と突き合わせるための例。
//!
//! 使い方（リポジトリの根で。入力は1行に1つの JSON、出力も同じ順に1行に1つの JSON）:
//!   cargo run --release -p nogoji-model --features llama --example intent_fix_probe -- <モード> <in.jsonl> [--dict …] [--zenz … --q …]
//!
//! - `candidates`: `{"hira"}` → `{"hira", "cands": [[意図した平仮名, 起き方], …]}`（辞書もモデルも使わない）
//! - `detect`: `{"text"}` → 文全体（行に分けない・守る範囲も見ない。Python の試作と同じ）の直す所の並び
//!   `[[kind, start, end, orig, cand, cause], …]`（辞書だけ使う。採点しない）
//! - `lines`: アプリの行（下の `step` と同じ入力）に、モデルを使わずに意図どおりの直しを通し、直す所ごとに採点するはずの
//!   3つの行を出す → `{"id", "skipped", "line_skips", "proposals": [[kind, start, end, orig, cand, cause, blocked, cand_line,
//!   base_line, cur_line], …]}`（辞書だけ使う。偽の採点は行ごとに違う点数を返すだけなので、当てる直しは決まらない）
//! - `score-lines`: `{"line"}` → `{"line", "lp"}`（段階2 のモデルの採点。採点できない行は `lp` が null）
//! - `step`: `run_dataset --mode app` の行（`romaji_output`（null なら `stage1_output`）`stage2_status` `outcome_text`
//!   `stage2_kept` `stage2_reverted`）に、意図どおりの直しだけを通す → `{"id", "intent_fix", "text", "kept", "reverted", "ms", "score_calls"}`。
//!   入力は、意図どおりの直しを足す前の版で書いた行にする（後の版の行は、`stage2_kept` に直しがもう入っている）。
//!   romaji 段階の窓は行に残っていないので渡さない（守る範囲はコード・URL だけ）
//!
//! 文を端末に出さないため、結果は標準出力（ファイルへ向ける）にだけ書く。

#[path = "support/mod.rs"]
mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_core::{KeptEdit, RevertedChange, Stage2Outcome, Stage2Status, SudachiReading};
use nogoji_model::intent_fix::{apply_intent_fix, find_proposals, typo_candidates};
use nogoji_model::romaji_full::{LineScore, LineScorer};
use nogoji_model::ModelError;
use serde_json::{json, Value};
use support::{load_proofreader, read_jsonl, Args, BoxError};

fn text_field<'a>(row: &'a Value, key: &str) -> Result<&'a str, BoxError> {
    row.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} がない行がある").into())
}

fn write_rows(rows: impl IntoIterator<Item = Result<Value, BoxError>>) -> Result<(), BoxError> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for row in rows {
        writeln!(out, "{}", row?)?;
    }
    Ok(())
}

/// `{"hira"}` の行の候補。
fn candidates(input: &Path) -> Result<(), BoxError> {
    write_rows(read_jsonl(input)?.iter().map(|row| {
        let hira = text_field(row, "hira")?;
        let cands: Vec<Value> = typo_candidates(hira)
            .into_iter()
            .map(|(out, cause)| json!([out, cause.as_str()]))
            .collect();
        Ok(json!({ "hira": hira, "cands": cands }))
    }))
}

/// `{"text"}` の行の直す所。
fn detect(input: &Path, args: &Args) -> Result<(), BoxError> {
    let analyzer = SudachiReading::open(&args.dict)?;
    write_rows(read_jsonl(input)?.iter().map(|row| {
        let found = find_proposals(&analyzer, text_field(row, "text")?)?;
        let rows: Vec<Value> = found
            .iter()
            .map(|p| json!([p.kind, p.start, p.end, p.orig, p.cand, p.cause.as_str()]))
            .collect();
        Ok(Value::Array(rows))
    }))
}

/// `{"line"}` の行を採点する。
fn score_lines(input: &Path, args: &Args) -> Result<(), BoxError> {
    let mut proofreader = load_proofreader(args)?;
    write_rows(read_jsonl(input)?.iter().map(|row| {
        let line = text_field(row, "line")?;
        let lp = match proofreader.score_line(line) {
            Some(Ok(score)) => Some(score.log_prob),
            Some(Err(_)) => None,
            None => return Err("段階2 のモデルが採点できない".into()),
        };
        Ok(json!({ "line": line, "lp": lp }))
    }))
}

/// アプリの行の、意図どおりの直しの前の絞り込みの結果。
fn outcome_of(row: &Value) -> Result<Stage2Outcome, BoxError> {
    let status: Stage2Status = serde_json::from_value(row.get("stage2_status").cloned().unwrap_or(Value::Null))?;
    let kept: Vec<KeptEdit> = serde_json::from_value(row.get("stage2_kept").cloned().unwrap_or(Value::Null))?;
    let reverted: Vec<RevertedChange> =
        serde_json::from_value(row.get("stage2_reverted").cloned().unwrap_or(Value::Null))?;
    Ok(Stage2Outcome {
        status,
        text: text_field(row, "outcome_text")?.to_string(),
        kept,
        reverted,
    })
}

/// 段階2 に渡した文（romaji 段階を通さなかった行は段階1 の出力）。
fn base_of(row: &Value) -> Result<&str, BoxError> {
    match row.get("romaji_output").and_then(Value::as_str) {
        Some(text) => Ok(text),
        None => text_field(row, "stage1_output"),
    }
}

/// 行ごとに違う点数を返し、点数から行を引けるようにする偽の採点（モデルを使わない `lines` モード用）。
#[derive(Default)]
struct LineRegistry {
    lines: Vec<String>,
}

impl LineScorer for LineRegistry {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.lines.push(line.to_string());
        Ok(LineScore {
            log_prob: -(self.lines.len() as f64),
            tokens: 0,
            chars: 0,
            end_log_prob: 0.0,
        })
    }
}

impl LineRegistry {
    fn line(&self, score: Option<f64>) -> Option<&str> {
        let index = (-score?) as usize;
        self.lines.get(index.checked_sub(1)?).map(String::as_str)
    }
}

/// アプリの行に、モデルを使わずに意図どおりの直しを通し、採点するはずの行を出す。
fn lines(input: &Path, args: &Args) -> Result<(), BoxError> {
    let analyzer = SudachiReading::open(&args.dict)?;
    let never = AtomicBool::new(false);
    write_rows(read_jsonl(input)?.iter().map(|row| {
        let mut registry = LineRegistry::default();
        let (_, output) = apply_intent_fix(base_of(row)?, outcome_of(row)?, &[], &analyzer, &mut registry, &never)?;
        let proposals: Vec<Value> = output
            .proposals
            .iter()
            .map(|s| {
                let p = &s.proposal;
                let found = [s.lp_cand, s.lp_base, s.lp_cur].map(|score| registry.line(score));
                json!([p.kind, p.start, p.end, p.orig, p.cand, p.cause.as_str(), s.blocked, found[0], found[1], found[2]])
            })
            .collect();
        Ok(json!({ "id": row.get("id"), "skipped": output.skipped, "line_skips": output.line_skips, "proposals": proposals }))
    }))
}

/// アプリの行に、意図どおりの直しだけを通す。
fn step(input: &Path, args: &Args) -> Result<(), BoxError> {
    let mut proofreader = load_proofreader(args)?;
    let never = AtomicBool::new(false);
    write_rows(read_jsonl(input)?.iter().map(|row| {
        let base = base_of(row)?;
        let started = Instant::now();
        let fixed = proofreader.intent_fix(base, outcome_of(row)?, &[], &never)?;
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let (outcome, output) = fixed.ok_or("段階2 のモデルが採点できない")?;
        Ok(json!({
            "id": row.get("id"), "intent_fix": output, "text": outcome.text, "kept": outcome.kept,
            "reverted": outcome.reverted, "ms": ms, "score_calls": output.score_calls,
        }))
    }))
}

fn main() -> Result<(), BoxError> {
    let mut raw = std::env::args().skip(1);
    let mode = raw
        .next()
        .ok_or("モードがない（candidates / detect / lines / score-lines / step）")?;
    let input = PathBuf::from(raw.next().ok_or("入力のファイルがない")?);
    let args = Args::parse(raw)?;
    match mode.as_str() {
        "candidates" => candidates(&input),
        "detect" => detect(&input, &args),
        "lines" => lines(&input, &args),
        "score-lines" => score_lines(&input, &args),
        "step" => step(&input, &args),
        other => Err(format!("知らないモード: {other}").into()),
    }
}
