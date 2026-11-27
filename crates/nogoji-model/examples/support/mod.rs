//! 例（run_dataset / bench）で共有する部品: 引数、モデルの読み込み、JSONL、メモリの計測。

#![allow(dead_code)]

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use nogoji_model::{FlashAttention, Proofreader, ProofreaderConfig, Stage1Settings};
use serde_json::Value;

pub type BoxError = Box<dyn std::error::Error>;

/// リポジトリの根（このクレートの2つ上）
const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const DEFAULT_ZENZ: &str = "models/zenz/zenz-v3.2-small-Q5_K_M.gguf";
const DEFAULT_Q: &str = "models/nogoji-proofread-v1-Q8_0.gguf";
const DEFAULT_DICT: &str = "eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";
const DICT_ENV: &str = "NOGOJI_SUDACHI_DICT";
const DEFAULT_OUT_DIR: &str = "data/rust-model";

#[derive(Debug)]
pub struct Args {
    pub name: Option<String>,
    pub mode: Option<String>,
    pub datasets: Vec<PathBuf>,
    pub python_stage1: Option<PathBuf>,
    pub out_dir: PathBuf,
    pub zenz: PathBuf,
    pub q: PathBuf,
    pub dict: PathBuf,
    pub flash: FlashAttention,
    pub zenz_flash: FlashAttention,
    pub q_ctx: Option<u32>,
    pub limit: Option<usize>,
    pub repeat: Option<usize>,
    /// 段階1 の閾値（省くと本番の 3）
    pub threshold: Option<f64>,
    pub cpu: bool,
    /// 段階1 だけ（方式Q を読み込まない）
    pub no_q: bool,
    /// romaji 段階を通さない（従来の流れ）
    pub no_romaji: bool,
    /// 全文ローマ字の段階に判定役を通す（run_romaji_full。方式Q を読み込む）
    pub judge: bool,
}

fn repo_path(relative: &str) -> PathBuf {
    Path::new(REPO_ROOT).join(relative)
}

fn parse_flash(value: &str) -> Result<FlashAttention, BoxError> {
    match value {
        "disabled" => Ok(FlashAttention::Disabled),
        "auto" => Ok(FlashAttention::Auto),
        "enabled" => Ok(FlashAttention::Enabled),
        other => Err(format!("flash の値が不正: {other}（disabled / auto / enabled）").into()),
    }
}

impl Args {
    fn defaults() -> Self {
        Self {
            out_dir: repo_path(DEFAULT_OUT_DIR),
            zenz: repo_path(DEFAULT_ZENZ),
            q: repo_path(DEFAULT_Q),
            dict: std::env::var(DICT_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|_| repo_path(DEFAULT_DICT)),
            flash: FlashAttention::Auto,
            zenz_flash: FlashAttention::Disabled,
            name: None,
            mode: None,
            datasets: Vec::new(),
            python_stage1: None,
            q_ctx: None,
            limit: None,
            repeat: None,
            threshold: None,
            cpu: false,
            no_q: false,
            no_romaji: false,
            judge: false,
        }
    }

    pub fn parse(raw: impl Iterator<Item = String>) -> Result<Self, BoxError> {
        let mut args = Self::defaults();
        let mut raw = raw.peekable();
        while let Some(flag) = raw.next() {
            if flag == "--cpu" {
                args.cpu = true;
                continue;
            }
            if flag == "--no-q" {
                args.no_q = true;
                continue;
            }
            if flag == "--no-romaji" {
                args.no_romaji = true;
                continue;
            }
            if flag == "--judge" {
                args.judge = true;
                continue;
            }
            let value = raw.next().ok_or_else(|| format!("{flag} の値がない"))?;
            if flag == "--dataset" {
                // 続けて複数のファイルを渡せる（次の -- で始まる引数の手前まで）
                args.datasets.push(PathBuf::from(value));
                while let Some(next) = raw.next_if(|next| !next.starts_with("--")) {
                    args.datasets.push(PathBuf::from(next));
                }
                continue;
            }
            args.set(&flag, value)?;
        }
        Ok(args)
    }

    fn set(&mut self, flag: &str, value: String) -> Result<(), BoxError> {
        match flag {
            "--name" => self.name = Some(value),
            "--mode" => self.mode = Some(value),
            "--python-stage1" => self.python_stage1 = Some(PathBuf::from(value)),
            "--out-dir" => self.out_dir = PathBuf::from(value),
            "--zenz" => self.zenz = PathBuf::from(value),
            "--q" => self.q = PathBuf::from(value),
            "--dict" => self.dict = PathBuf::from(value),
            "--flash" => self.flash = parse_flash(&value)?,
            "--zenz-flash" => self.zenz_flash = parse_flash(&value)?,
            "--q-ctx" => self.q_ctx = Some(value.parse()?),
            "--limit" => self.limit = Some(value.parse()?),
            "--repeat" => self.repeat = Some(value.parse()?),
            "--threshold" => self.threshold = Some(value.parse()?),
            other => return Err(format!("知らない引数: {other}").into()),
        }
        Ok(())
    }

    pub fn config(&self) -> Result<ProofreaderConfig, BoxError> {
        let mut config = ProofreaderConfig::new(&self.zenz, &self.q, &self.dict);
        config.q.flash_attention = self.flash;
        config.zenz.flash_attention = self.zenz_flash;
        if let Some(size) = self.q_ctx {
            config.q.context_size = size;
        }
        if let Some(threshold) = self.threshold {
            config.stage1 = Stage1Settings::new(threshold)?;
        }
        if self.no_q {
            config.q_model = None;
        }
        if self.no_romaji {
            config.romaji = nogoji_model::romaji::RomajiSettings { enabled: false };
        }
        if self.cpu {
            config.zenz.gpu = false;
            config.q.gpu = false;
        }
        Ok(config)
    }
}

pub fn load_proofreader(args: &Args) -> Result<Proofreader, BoxError> {
    Ok(Proofreader::load(&args.config()?)?)
}

pub fn read_jsonl(path: &Path) -> Result<Vec<Value>, BoxError> {
    let file = std::fs::File::open(path).map_err(|e| format!("読めない: {}: {e}", path.display()))?;
    let mut rows = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if !line.trim().is_empty() {
            rows.push(serde_json::from_str(&line)?);
        }
    }
    Ok(rows)
}

pub fn write_jsonl(path: &Path, rows: &[Value]) -> Result<(), BoxError> {
    let mut out = BufWriter::new(std::fs::File::create(path)?);
    for row in rows {
        serde_json::to_writer(&mut out, row)?;
        out.write_all(b"\n")?;
    }
    out.flush()?;
    eprintln!("保存: {}（{} 行）", path.display(), rows.len());
    Ok(())
}

/// このプロセスの常駐メモリ（RSS、MB）。`ps` で測る。
pub fn rss_mb() -> Result<f64, BoxError> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    let kb: f64 = String::from_utf8(output.stdout)?.trim().parse()?;
    Ok(kb / 1024.0)
}

/// このプロセスの物理メモリの使用量（macOS の footprint。Metal のバッファも含む）。`footprint` コマンドで測る。
pub fn footprint() -> Result<String, BoxError> {
    let output = Command::new("footprint")
        .args(["-p", &std::process::id().to_string()])
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(text
        .lines()
        .find(|line| line.contains("Footprint:") || line.contains("phys_footprint"))
        .unwrap_or("")
        .trim()
        .to_string())
}

/// romaji 段階だけを通した行（Python の romaji_fix の候補ファイルの行と、materialize の出力を合わせた形）。
pub fn romaji_row(proofreader: &mut Proofreader, item: &Value) -> Result<Value, BoxError> {
    use nogoji_model::romaji::ROMAJI_THRESHOLD;
    use serde_json::json;
    use std::sync::atomic::AtomicBool;
    let source = item.get("source").and_then(Value::as_str).ok_or("行に source がない")?;
    let started = std::time::Instant::now();
    let output = proofreader.romaji(source, ROMAJI_THRESHOLD, &AtomicBool::new(false))?;
    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
    let spans: Vec<Value> = output
        .spans
        .iter()
        .map(|s| {
            let choice = s.choice.as_ref();
            json!({
                "span": [s.span.0, s.span.1], "latin": s.latin, "romaji_word": s.romaji_word, "layouts": s.layouts,
                "kana_candidates": s.kana_candidates, "shortlist": s.shortlist, "forms": s.forms,
                "converted_forms": s.converted_forms, "truncated_plain": s.truncated_plain,
                "truncated_reverted": s.truncated_reverted, "skipped": s.skipped,
                "start": choice.map(|c| c.start), "end": choice.map(|c| c.end), "text": choice.map(|c| c.text.clone()),
                "margin": choice.map(|c| c.margin), "cost": choice.map(|c| c.cost), "original_lm": s.original_lm,
                "top": s.top,
            })
        })
        .collect();
    let mut row = item.as_object().cloned().unwrap_or_default();
    row.insert("romaji_fix".into(), json!({ "spans": spans }));
    row.insert("output".into(), json!(output.text));
    row.insert("edits".into(), json!(output.edits));
    row.insert("latency_ms".into(), json!(latency_ms));
    row.insert("finish_reason".into(), json!("stop"));
    row.insert("model".into(), json!("rust-romaji"));
    Ok(Value::Object(row))
}
