//! データセット（JSONL）を Rust の実装に通し、Python の出力と同じ形の JSONL を書く。
//! `cd eval && uv run python -m nogoji_eval.report <file>` で採点できる。
//!
//! 使い方（リポジトリの根で）:
//!   cargo run --release -p nogoji-model --example run_dataset -- \
//!     --name typo-dev --mode full --dataset eval/datasets/typo_typical_dev.jsonl
//!
//! --mode
//!   stage1   段階1 だけ。rust-zenz-recheck-<name>__both-m3-noproper__nothink.jsonl（と候補の記録）
//!            2語か3語をまとめて確かめる処理（Rust だけ）が文を変えることがあるので、その分は Python の出力と違う
//!   full     段階1 → 段階2 → 絞り込み → 採点で戻す処理。上に加えて rust-c-q__<name>__{raw,filtered}.jsonl
//!   q-on-py  Python の段階1 の出力（--python-stage1）を段階2 に通す。rust-q-on-py-c__<name>__{raw,filtered}.jsonl
//!   （full と q-on-py の filtered の行は、アプリと同じく、段階2 の変更を採点で戻す処理（`score_gate`。Rust だけ）と
//!   意図どおりの直し（`intent_fix`。Rust だけ）も通す）
//!   app      アプリの入口 Proofreader::proofread() をそのまま通す。rust-app__<name>.jsonl（output は final_text）
//!   romaji   romaji 段階だけ（閾値 6）。rust-romaji__<name>.jsonl（Python の romaji_fix の候補ファイルと同じ中身）
//!
//! そのほか: --out-dir（既定 data/rust-model）、--flash disabled|auto|enabled（方式Q。既定 auto）、
//! --threshold X（段階1 の閾値。既定 3）、--q-ctx N（方式Q のコンテキスト長。既定 4096）、--limit N、--zenz / --q / --dict（モデルと辞書の場所）。
//! 文は表示しない（非公開の評価用データの文を端末やログに出さないため）。件数と時間だけを表示する。

#[path = "support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use serde_json::{json, Map, Value};

use nogoji_model::q_format::Q_PROMPT_NAME;
use nogoji_model::{ProofreadError, ProofreadResult, Proofreader, Stage1Output, Stage2Output};
use support::{load_proofreader, read_jsonl, write_jsonl, Args, BoxError};

const STAGE1_MODEL: &str = "zenz-recheck-v3.2-small";
const STAGE1_VARIANT: &str = "both-m3-noproper";
const BACKEND: &str = "rust-llama-cpp-2";
const SPLIT: &str = "lines";
const PROGRESS_INTERVAL: usize = 25;

/// 出力の行に残す、方式Q のモデルのファイル名（--q で変えたときも正しい名前を残す）
static Q_MODEL_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn q_model_name() -> &'static str {
    Q_MODEL_NAME.get().map_or("", String::as_str)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Stage1,
    Full,
    QOnPython,
    /// アプリの入口 `Proofreader::proofread()` をそのまま通す
    App,
    /// romaji 段階だけ（段階1 を通さない）。Python の romaji_fix の候補ファイルと同じ形で書く
    Romaji,
}

fn parse_mode(name: &str) -> Result<Mode, BoxError> {
    match name {
        "stage1" => Ok(Mode::Stage1),
        "full" => Ok(Mode::Full),
        "q-on-py" => Ok(Mode::QOnPython),
        "app" => Ok(Mode::App),
        "romaji" => Ok(Mode::Romaji),
        other => Err(format!("--mode が不正: {other}（stage1 / full / q-on-py / app / romaji）").into()),
    }
}

/// `--no-q`（段階2 を読み込まない）のときは、段階2 を飛ばして段階1 だけを書く。
fn effective_mode(mode: Mode, no_q: bool) -> Result<Mode, BoxError> {
    match (mode, no_q) {
        (Mode::QOnPython, true) => Err("--mode q-on-py には方式Q が要る（--no-q とは一緒に使えない）".into()),
        (Mode::Full, true) => {
            eprintln!("--no-q なので段階2 を飛ばし、段階1 の出力だけを書く");
            Ok(Mode::Stage1)
        }
        (mode, _) => Ok(mode),
    }
}

fn ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn as_object(item: &Value) -> Map<String, Value> {
    item.as_object().cloned().unwrap_or_default()
}

fn text_of<'a>(item: &'a Value, key: &str) -> Result<&'a str, BoxError> {
    item.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("行に {key} がない").into())
}

/// Python の zenz_recheck materialize の行と同じ形。
fn stage1_row(item: &Value, stage1: &Stage1Output, latency_ms: u64) -> Value {
    let mut row = as_object(item);
    let edits: Vec<Value> = stage1
        .edits
        .iter()
        .map(|e| json!([e.start, e.end, e.before, e.after]))
        .collect();
    let fields = json!({
        "model": STAGE1_MODEL, "prompt": STAGE1_VARIANT, "reasoning_enabled": false,
        "output": stage1.text, "reasoning": "", "finish_reason": "stop", "latency_ms": latency_ms,
        "usage": {}, "edits": edits, "backend": BACKEND,
    });
    row.extend(as_object(&fields));
    Value::Object(row)
}

fn candidates_row(item: &Value, stage1: &Stage1Output) -> Result<Value, BoxError> {
    Ok(json!({ "id": item.get("id"), "candidates": serde_json::to_value(&stage1.candidates)? }))
}

struct Stage1Result {
    text: String,
    model: String,
    latency_ms: u64,
}

fn usage(stage2: &Stage2Output) -> Value {
    json!({
        "prompt_tokens": stage2.prompt_tokens,
        "completion_tokens": stage2.completion_tokens,
        "total_tokens": stage2.prompt_tokens + stage2.completion_tokens,
    })
}

/// Python の q_infer の生の出力の行と同じ形。段階2 が失敗した行は error 付き（出力は空）。
fn raw_row(
    item: &Value,
    stage1: &Stage1Result,
    stage2: &Result<Stage2Output, ProofreadError>,
    stage2_ms: u64,
) -> Value {
    let mut row = as_object(item);
    let common = json!({
        "model": q_model_name(), "backend": BACKEND, "prompt": Q_PROMPT_NAME, "reasoning_enabled": false,
        "split": SPLIT, "reasoning": "", "stage1_output": stage1.text, "stage1_model": stage1.model,
        "stage1_latency_ms": stage1.latency_ms, "stage2_latency_ms": stage2_ms,
        "latency_ms": stage1.latency_ms + stage2_ms,
    });
    row.extend(as_object(&common));
    let result = match stage2 {
        Ok(output) => json!({
            "output": output.text, "finish_reason": output.finish_reason.as_str(), "usage": usage(output),
            "split_count": output.split_count, "eos_stripped": output.eos_stripped, "skipped_lines": output.skipped_lines,
        }),
        Err(error) => json!({ "output": "", "finish_reason": null, "usage": {}, "error": error.to_string() }),
    };
    row.extend(as_object(&result));
    Value::Object(row)
}

/// Python の q_infer の絞り込んだ行と同じ形（`output` は Python の final_output の文）。`final_text` はアプリに見せる文。
/// アプリと同じ `finish_stage2()`（`pipeline::finish_scored`）を通す。漢字を足す変更を戻す処理（`kanji_addition`）、
/// 半分だけ残った書き換えのもう半分を戻す処理（`orphan_half`）、漢字の削除を戻す処理（`kanji_deletion`）と、段階2 の変更を採点で戻す処理（`score_gate`）は Rust だけなので、`output` はその分だけ Python と違うことがある。
fn filtered_row(proofreader: &mut Proofreader, raw: &Value, stage1_text: &str) -> Result<Value, BoxError> {
    let mut row = as_object(raw);
    if row.contains_key("error") {
        row.insert("prompt".into(), json!(format!("{Q_PROMPT_NAME}-filtered")));
        return Ok(Value::Object(row));
    }
    let stage2_text = text_of(raw, "output")?.to_string();
    let finished = proofreader.finish_stage2(stage1_text, &stage2_text, &AtomicBool::new(false))?;
    let outcome = finished.outcome;
    let fields = json!({
        "output": outcome.text, "prompt": format!("{Q_PROMPT_NAME}-filtered"), "stage2_output": stage2_text,
        "stage2_wrapped": outcome.is_wrapped(), "stage2_status": outcome.status,
        "stage2_kept": outcome.kept, "stage2_reverted": outcome.reverted, "final_text": finished.final_text,
        "score_gate": finished.score_gate, "intent_fix": finished.intent_fix,
    });
    row.extend(as_object(&fields));
    Ok(Value::Object(row))
}

#[derive(Default)]
struct Outputs {
    stage1: Vec<Value>,
    candidates: Vec<Value>,
    raw: Vec<Value>,
    filtered: Vec<Value>,
    app: Vec<Value>,
}

/// `proofread()` の結果の行。`output` はアプリに見せる文（`final_text`）。
/// `outcome_text` は Python の filtered と同じ文（段階2 があるとき）。ただし、漢字を足す変更を戻す処理（`kanji_addition`）、
/// 半分だけ残った書き換えのもう半分を戻す処理（`orphan_half`）、漢字の隣から漢字を消しただけの変更を戻す処理
/// （`kanji_deletion`）と、段階2 の変更を採点で戻す処理（`score_gate`）は
/// Rust だけなので、その分は Python と違うことがある。
/// `stage2_reverted` の `reason` で、どの処理が戻したかがわかる（`kanji_added` が漢字を足す変更を戻したもの、
/// `partner_reverted` が半分だけ残った書き換えのもう半分を戻したもの、`low_score_gain` が採点で戻したもの、`replaced_by_intent_fix` が意図どおりの直しと重なって戻したもの）。
/// `output` は最後にひらがなにする処理（`kana_style`。Rust だけ。既定で通す）の後の文。ひらがなにした箇所は `kana_style_edits`。
/// `split_kanji` は段階1 の最初の、1字ずつに割れた漢字を直す処理（Rust だけ）の置き換え（`edits`）と数（`stats`）。
/// `intent_fix` は意図どおりの直し（Rust だけ）の記録（`IntentFixOutput`: 直す所すべてと3つの行の点数・守る範囲で外したか
/// `blocked`、当てた番号の並び `chosen`、飛ばした理由 `skipped` / `line_skips`、採点の失敗 `failed_scores`）。
fn app_row(item: &Value, result: &Result<ProofreadResult, ProofreadError>, latency_ms: u64) -> Value {
    let mut row = as_object(item);
    let fields = match result {
        Ok(result) => json!({
            "model": format!("rust-app({})", q_model_name()), "prompt": "app", "backend": BACKEND,
            "output": result.final_text, "finish_reason": result.stage2.as_ref().map_or("stop", |s| s.finish_reason.as_str()),
            "latency_ms": latency_ms, "stage1_output": result.stage1.text,
            "split_kanji": result.split_kanji, "split_kanji_ms": result.timings.split_kanji_ms,
            "stage2_output": result.stage2.as_ref().map(|s| s.text.clone()),
            "outcome_text": result.outcome.as_ref().map(|o| o.text.clone()),
            "stage2_status": result.outcome.as_ref().map(|o| o.status),
            "stage2_kept": result.outcome.as_ref().map(|o| &o.kept),
            "stage2_reverted": result.reverted(),
            "score_gate": result.score_gate, "score_gate_ms": result.timings.score_gate_ms,
            "intent_fix": result.intent_fix, "intent_fix_ms": result.timings.intent_fix_ms,
            "unproofread_lines": result.unproofread_lines(),
            "romaji_output": result.romaji.as_ref().map(|r| r.text.clone()),
            "romaji_edits": result.romaji_edits(),
            "romaji_ms": result.timings.romaji_ms,
            "kana_style_edits": result.kana_style_edits(),
            "kana_style_failed": result.kana_style.as_ref().map(|kana| kana.failed),
            "kana_style_ms": result.timings.kana_style_ms,
        }),
        Err(error) => json!({
            "model": "rust-app", "prompt": "app", "output": "", "finish_reason": null,
            "latency_ms": latency_ms, "error": error.to_string(),
        }),
    };
    row.extend(as_object(&fields));
    Value::Object(row)
}

fn run_app(proofreader: &mut Proofreader, item: &Value, out: &mut Outputs) -> Result<(), BoxError> {
    let started = Instant::now();
    let result = proofreader.proofread(text_of(item, "source")?, &AtomicBool::new(false));
    if let Err(error) = &result {
        eprintln!("  エラー: {}: {error}", text_of(item, "id")?);
    }
    out.app.push(app_row(item, &result, ms(started)));
    Ok(())
}

fn run_stage1(proofreader: &mut Proofreader, item: &Value, out: &mut Outputs) -> Result<Stage1Result, BoxError> {
    let source = text_of(item, "source")?;
    let started = Instant::now();
    let stage1 = proofreader.stage1(source, &AtomicBool::new(false))?;
    let latency_ms = ms(started);
    out.stage1.push(stage1_row(item, &stage1, latency_ms));
    out.candidates.push(candidates_row(item, &stage1)?);
    Ok(Stage1Result {
        text: stage1.text,
        model: STAGE1_MODEL.to_string(),
        latency_ms,
    })
}

fn python_stage1(by_id: &HashMap<String, Value>, item: &Value) -> Result<Stage1Result, BoxError> {
    let id = text_of(item, "id")?;
    let row = by_id.get(id).ok_or_else(|| format!("Python の段階1 に {id} がない"))?;
    if text_of(row, "source")? != text_of(item, "source")? {
        return Err(format!("Python の段階1 の {id} は元の文が違う").into());
    }
    Ok(Stage1Result {
        text: text_of(row, "output")?.to_string(),
        model: text_of(row, "model")?.to_string(),
        latency_ms: row.get("latency_ms").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn run_stage2(
    proofreader: &mut Proofreader,
    item: &Value,
    stage1: &Stage1Result,
    out: &mut Outputs,
) -> Result<(), BoxError> {
    let started = Instant::now();
    let stage2 = proofreader.stage2(&stage1.text, &AtomicBool::new(false));
    let stage2_ms = ms(started);
    if let Err(error) = &stage2 {
        eprintln!("  エラー: {}: {error}", text_of(item, "id")?);
    }
    let raw = raw_row(item, stage1, &stage2, stage2_ms);
    out.filtered.push(filtered_row(proofreader, &raw, &stage1.text)?);
    out.raw.push(raw);
    Ok(())
}

fn load_python_stage1(args: &Args) -> Result<HashMap<String, Value>, BoxError> {
    let path = args
        .python_stage1
        .as_ref()
        .ok_or("--mode q-on-py には --python-stage1 が要る")?;
    let mut by_id = HashMap::new();
    for row in read_jsonl(path)? {
        by_id.insert(text_of(&row, "id")?.to_string(), row);
    }
    Ok(by_id)
}

fn run_items(args: &Args, mode: Mode, proofreader: &mut Proofreader, items: &[Value]) -> Result<Outputs, BoxError> {
    let python = if mode == Mode::QOnPython {
        load_python_stage1(args)?
    } else {
        HashMap::new()
    };
    let mut out = Outputs::default();
    for (index, item) in items.iter().enumerate() {
        if mode == Mode::Romaji {
            out.app.push(support::romaji_row(proofreader, item)?);
            progress(index, items.len());
            continue;
        }
        if mode == Mode::App {
            run_app(proofreader, item, &mut out)?;
            progress(index, items.len());
            continue;
        }
        let stage1 = match mode {
            Mode::QOnPython => python_stage1(&python, item)?,
            Mode::Stage1 | Mode::Full | Mode::App | Mode::Romaji => run_stage1(proofreader, item, &mut out)?,
        };
        if mode != Mode::Stage1 {
            run_stage2(proofreader, item, &stage1, &mut out)?;
        }
        progress(index, items.len());
    }
    Ok(out)
}

fn progress(index: usize, total: usize) {
    if (index + 1) % PROGRESS_INTERVAL == 0 || index + 1 == total {
        eprintln!("  {}/{total}", index + 1);
    }
}

fn write_outputs(out_dir: &Path, name: &str, mode: Mode, out: &Outputs) -> Result<(), BoxError> {
    let file = |stem: String| -> PathBuf { out_dir.join(format!("{stem}.jsonl")) };
    if mode == Mode::App {
        return write_jsonl(&file(format!("rust-app__{name}")), &out.app);
    }
    if mode == Mode::Romaji {
        return write_jsonl(&file(format!("rust-romaji__{name}")), &out.app);
    }
    if mode != Mode::QOnPython {
        write_jsonl(
            &file(format!("rust-zenz-recheck-{name}__{STAGE1_VARIANT}__nothink")),
            &out.stage1,
        )?;
        write_jsonl(&file(format!("rust-zenz-candidates-{name}")), &out.candidates)?;
    }
    let prefix = if mode == Mode::QOnPython {
        "rust-q-on-py-c"
    } else {
        "rust-c-q"
    };
    if mode != Mode::Stage1 {
        write_jsonl(&file(format!("{prefix}__{name}__raw")), &out.raw)?;
        write_jsonl(&file(format!("{prefix}__{name}__filtered")), &out.filtered)?;
    }
    Ok(())
}

fn main() -> Result<(), BoxError> {
    let args = Args::parse(std::env::args().skip(1))?;
    let mode = effective_mode(parse_mode(args.mode.as_deref().unwrap_or("full"))?, args.no_q)?;
    let name = args.name.clone().ok_or("--name が要る")?;
    let mut items = Vec::new();
    for path in &args.datasets {
        items.extend(read_jsonl(path)?);
    }
    if let Some(limit) = args.limit {
        items.truncate(limit);
    }
    let q_name = args
        .q
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Q_MODEL_NAME.get_or_init(|| q_name);
    let mut proofreader = load_proofreader(&args)?;
    eprintln!("読み込み: {:?}", proofreader.load_timings());
    let started = Instant::now();
    let out = run_items(&args, mode, &mut proofreader, &items)?;
    std::fs::create_dir_all(&args.out_dir)?;
    write_outputs(&args.out_dir, &name, mode, &out)?;
    let errors = out
        .raw
        .iter()
        .chain(&out.app)
        .filter(|row| row.get("error").is_some())
        .count();
    eprintln!(
        "{} 件 / {:.1} 秒 / 段階2 のエラー {errors} 件 / 保存先 {}",
        items.len(),
        started.elapsed().as_secs_f64(),
        args.out_dir.display()
    );
    Ok(())
}
