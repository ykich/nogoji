//! 全文ローマ字の段階だけを、データセット（JSONL）に通す。行の形は Python の
//! `nogoji_eval.romaji_full_eval run` の出力（eval/outputs/romaji-full/<tag>.jsonl）と同じなので、行ごとに比べられる。
//!
//! 使い方（リポジトリの根で）:
//!   cargo run --release -p nogoji-model --example run_romaji_full -- \
//!     --dataset data/romaji_full/dev.jsonl --name dev
//!
//! 書くもの: <out-dir>/rust-romaji-full__<name>.jsonl（既定の out-dir は data/rust-model）。1行ずつ書いて flush する。
//! 閾値は Python の既定と同じ 4（`romaji_full::DEFAULT_THRESHOLD`）。段階1・romaji 段階・方式Q は通さない
//! （方式Q は読み込まない）。--limit N で先頭の N 行だけ。--zenz / --dict でモデルと辞書の場所を変えられる。
//! 文は表示しない。件数と時間だけを表示する。
//!
//! --judge で、fixer の後に判定役を通す（Python の `romaji_full_eval run --judge`。方式Q を読み込み、--q で場所を
//! 変えられる）。行の records・output は判定の後、output_unjudged は判定の前の出力、judge は決まり・採点の呼び出しの
//! 数・時間（Python の `judge_row` と同じ形）。
//!
//! 行に user_words（利用者の語のリスト）があれば、その行だけその語を使って直す（Python の `fixer_for_row`。同じリストの
//! 表は使い回す）。飛ばした語があれば、行の id と数と理由だけを表示する（語そのものは出さない）。

#[path = "support/mod.rs"]
mod support;

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_model::romaji_full::judge::{JudgeRule, Mode};
use nogoji_model::romaji_full::table::bundled_table;
use nogoji_model::romaji_full::user_words::parse_user_word_lines;
use nogoji_model::romaji_full::{UserWordTables, DEFAULT_THRESHOLD};
use nogoji_model::{JudgeStatus, Proofreader};
use serde_json::{json, Value};
use support::{read_jsonl, Args, BoxError};

const PROGRESS_INTERVAL: usize = 50;
const OUT_PREFIX: &str = "rust-romaji-full__";
/// 行の利用者の語のリストの鍵（Python の `romaji_full_data.USER_WORDS_KEY`）
const USER_WORDS_KEY: &str = "user_words";

/// 語のリスト → 表（同じリストは作り直さない）。
type UserWordCache = HashMap<Vec<String>, UserWordTables>;

fn main() -> Result<(), BoxError> {
    let mut args = Args::parse(std::env::args().skip(1))?;
    if args.threshold.is_some() || args.mode.is_some() {
        return Err("--threshold と --mode は使えない（閾値は Python の v9 と同じ 4 に固定）".into());
    }
    let [dataset] = args.datasets.as_slice() else {
        return Err("--dataset を1つ渡す".into());
    };
    let name = args.name.clone().ok_or("--name がない")?;
    let mut items = read_jsonl(dataset)?;
    if let Some(limit) = args.limit {
        items.truncate(limit);
    }
    // 判定役は方式Q の採点を使う。通さないときは方式Q を読み込まない
    args.no_q = !args.judge;
    let loaded = Instant::now();
    let mut proofreader = Proofreader::load(&args.config()?)?;
    // 判定役を切って読み込んだ（採点の場所を作れない・温めに失敗した）ままでは、判定なしの行を書いてしまう
    if args.judge && proofreader.romaji_judge() != JudgeStatus::Ready {
        return Err(format!("判定役を使えない: {:?}", proofreader.romaji_judge()).into());
    }
    eprintln!("読み込み {:.1}s / {} 行", loaded.elapsed().as_secs_f64(), items.len());
    std::fs::create_dir_all(&args.out_dir)?;
    let path: PathBuf = args.out_dir.join(format!("{OUT_PREFIX}{name}.jsonl"));
    let mut out = BufWriter::new(File::create(&path)?);
    let started = Instant::now();
    let mut cache = UserWordCache::new();
    for (index, item) in items.iter().enumerate() {
        let row = full_row(&mut proofreader, item, &mut cache, args.judge)?;
        serde_json::to_writer(&mut out, &row)?;
        out.write_all(b"\n")?;
        out.flush()?;
        if index % PROGRESS_INTERVAL == 0 {
            eprintln!("{index}/{}  {:.0}s", items.len(), started.elapsed().as_secs_f64());
        }
    }
    eprintln!(
        "書いた: {}（{} 行、{:.0}s）",
        path.display(),
        items.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Python の `romaji_full_eval.run` の行と同じ形: 入力の行に output・records・threshold・context_words・latency_ms を足す。
/// `judge` なら判定役も通す（`judge_row` と同じく output_unjudged と judge を足す。latency_ms は fixer だけ）。
fn full_row(
    proofreader: &mut Proofreader,
    item: &Value,
    cache: &mut UserWordCache,
    judge: bool,
) -> Result<Value, BoxError> {
    let source = item.get("source").and_then(Value::as_str).ok_or("行に source がない")?;
    let user = user_words_for_row(item, cache)?;
    let never = AtomicBool::new(false);
    let started = Instant::now();
    let output = proofreader.romaji_full_with(source, DEFAULT_THRESHOLD, &never, user)?;
    let latency_ms = elapsed_ms(started);
    let mut row = item.as_object().cloned().ok_or("行が JSON のオブジェクトでない")?;
    row.insert("output".into(), json!(output.text));
    row.insert("records".into(), serde_json::to_value(&output.records)?);
    row.insert("threshold".into(), json!(DEFAULT_THRESHOLD));
    // Q8 の文脈の候補（--context-words）は採らなかったので、いつも false
    row.insert("context_words".into(), json!(false));
    row.insert("latency_ms".into(), json!(latency_ms));
    if judge {
        let started = Instant::now();
        let judged = proofreader
            .judge_romaji_full(source, &output, &never)?
            .ok_or("判定役の採点がない（方式Q がない・romaji 段階がオフ・判定役を切って読み込んだ）")?;
        let (rule, mode) = (JudgeRule::default(), Mode::default());
        row.insert("records".into(), serde_json::to_value(&judged.output.records)?);
        row.insert("output".into(), json!(judged.output.text));
        row.insert("output_unjudged".into(), json!(output.text));
        row.insert(
            "judge".into(),
            json!({"delta": rule.delta, "norm": rule.norm.as_str(), "mode": mode.as_str(), "calls": judged.calls,
                   "latency_ms": elapsed_ms(started)}),
        );
    }
    Ok(Value::Object(row))
}

/// 行の user_words（利用者の語のリスト）の表（Python の `fixer_for_row`）。なければ（空のリストなど、Python で偽の値も）`None`。
/// 同じリストなら `cache` の表を使う。user_words が文字列のリストでなければエラー（データの誤り）。
fn user_words_for_row<'c>(item: &Value, cache: &'c mut UserWordCache) -> Result<Option<&'c UserWordTables>, BoxError> {
    let id = item.get("id").and_then(Value::as_str).unwrap_or("?");
    let Some(words) = item.get(USER_WORDS_KEY).filter(|w| !is_falsy(w)) else {
        return Ok(None);
    };
    let words: Vec<String> = words
        .as_array()
        .and_then(|list| list.iter().map(|w| w.as_str().map(str::to_string)).collect())
        .ok_or_else(|| format!("{id}: {USER_WORDS_KEY} は文字列のリスト"))?;
    if !cache.contains_key(&words) {
        let parsed = parse_user_word_lines(words.iter().map(String::as_str));
        if parsed.skipped_count() > 0 {
            let reasons: BTreeSet<&str> = parsed.skipped().iter().map(|s| s.reason.as_str()).collect();
            eprintln!(
                "warning: {id}: {USER_WORDS_KEY} の {} 語を飛ばした {reasons:?}",
                parsed.skipped_count()
            );
        }
        cache.insert(words.clone(), UserWordTables::new(&parsed, bundled_table()));
    }
    Ok(cache.get(&words))
}

/// Python の `not value`（null・false・0・空の文字列・空のリスト・空のオブジェクト）。
fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}
