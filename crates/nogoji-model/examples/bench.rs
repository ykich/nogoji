//! 読み込み時間・メモリ・1回あたりの処理時間・同じ入力の繰り返しを測る。
//!
//! 使い方（リポジトリの根で）:
//!   cargo run --release -p nogoji-model --example bench -- [--repeat 20] [--q-ctx 8192] [--flash auto]
//!
//! 文はこの計測のために作ったもの（データセットの文は使わない）。

#[path = "support/mod.rs"]
mod support;

use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nogoji_model::Proofreader;
use support::{footprint, load_proofreader, rss_mb, Args, BoxError};

/// 短い文（約 20 字、打ち間違い1つ）
const SHORT: &str = "明日の会議は十時からでよろしいでしょうか。資料はこちらで用意しまづ。";
/// 長い文（約 250 字、1行。打ち間違いと誤変換を1つずつ）
const LONG: &str = concat!(
    "先週の打ち合わせで決まった内容を共有します。新しい画面の設計は来月の半ばまでに固め、",
    "その後二週間で試作品を作る予定です。試作品ができたら、社内の数人に使ってもらい、",
    "操作に迷う場所や分かりにくい言葉を洗い出します。前回の反省として、確認の依頼が遅れたために",
    "作業が止まった時期がありました。今回は、判断が必要な点を早めに一覧にして、担当者に送るようにします。",
    "また、資料の置き場所を一つにまとめ、古い版が混ざらないように気をつけまう。",
    "ご意見があれば、今週中に返信してください。以上、よろしくお願いいたします。"
);
/// 英字の打ち間違いが残った段落（約 200 字、1行。romaji 段階が働く。文はこの計測のために作ったもの）
const ROMAJI_PARAGRAPH: &str = concat!(
    "来週の打ち合わせの資料は、共有のDrivenoフォルダに入れておきました。",
    "まだ見ていない人は、今週中にかkにんしてください。",
    "質問があればSlackniまとめて書いてもらえると助かります。",
    "前回の議事録もそこにあるので、あわせて読んでおいてくだsい。",
    "当日は十時からの予定です。よろしくお願いいたします。"
);
const DEFAULT_REPEAT: usize = 20;
const PERCENT_50: f64 = 0.50;
const PERCENT_95: f64 = 0.95;

/// nearest-rank 法のパーセンタイル（report.py と同じ）。
fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    let rank = (sorted.len() as f64 * fraction).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn load_average() -> String {
    Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default()
}

struct Series {
    totals: Vec<f64>,
    stage1: Vec<f64>,
    stage2: Vec<f64>,
    outputs: Vec<String>,
}

fn run_series(proofreader: &mut Proofreader, text: &str, count: usize) -> Result<Series, BoxError> {
    let cancel = AtomicBool::new(false);
    let mut series = Series {
        totals: Vec::new(),
        stage1: Vec::new(),
        stage2: Vec::new(),
        outputs: Vec::new(),
    };
    for _ in 0..count {
        let result = proofreader.proofread(text, &cancel)?;
        series.totals.push(result.timings.total_ms);
        series.stage1.push(result.timings.stage1_ms);
        series.stage2.push(result.timings.stage2_ms);
        series.outputs.push(result.final_text);
    }
    Ok(series)
}

fn summarize(label: &str, text: &str, series: &Series) {
    let sorted = |values: &[f64]| {
        let mut values = values.to_vec();
        values.sort_by(f64::total_cmp);
        values
    };
    let (total, stage1, stage2) = (sorted(&series.totals), sorted(&series.stage1), sorted(&series.stage2));
    let distinct = series.outputs.iter().collect::<std::collections::BTreeSet<_>>().len();
    let changed = series.outputs.first().is_some_and(|out| out != text);
    println!(
        "{label}: {} 字 × {} 回 | 合計 p50 {:.0} ms p95 {:.0} ms 最大 {:.0} ms | 段階1 p50 {:.0} p95 {:.0} | 段階2 p50 {:.0} p95 {:.0} | 出力の種類 {distinct}（変更あり: {changed}）",
        text.chars().count(),
        series.totals.len(),
        percentile(&total, PERCENT_50),
        percentile(&total, PERCENT_95),
        total.last().copied().unwrap_or(0.0),
        percentile(&stage1, PERCENT_50),
        percentile(&stage1, PERCENT_95),
        percentile(&stage2, PERCENT_50),
        percentile(&stage2, PERCENT_95),
    );
}

fn memory(label: &str) -> Result<(), BoxError> {
    println!(
        "メモリ（{label}）: RSS {:.0} MB / {}",
        rss_mb()?,
        footprint().unwrap_or_default()
    );
    Ok(())
}

/// 段階2 だけ（llama-server との比較用）。入力は段階1 を通さない元の文。
fn stage2_only(proofreader: &mut Proofreader, label: &str, text: &str, count: usize) -> Result<(), BoxError> {
    let cancel = AtomicBool::new(false);
    let mut times = Vec::new();
    let mut outputs = std::collections::BTreeSet::new();
    for _ in 0..count {
        let started = Instant::now();
        let output = proofreader.stage2(text, &cancel)?;
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        outputs.insert(output.text);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "段階2 だけ（{label}）: {} 字 × {count} 回 | p50 {:.0} ms p95 {:.0} ms | 出力の種類 {}",
        text.chars().count(),
        percentile(&times, PERCENT_50),
        percentile(&times, PERCENT_95),
        outputs.len()
    );
    for output in outputs {
        println!("  出力: {output}");
    }
    Ok(())
}

fn main() -> Result<(), BoxError> {
    let args = Args::parse(std::env::args().skip(1))?;
    let repeat = args.repeat.unwrap_or(DEFAULT_REPEAT);
    if args.mode.as_deref() == Some("stage2") {
        if args.no_q {
            println!("--no-q なので、段階2 だけの計測は飛ばす");
            return Ok(());
        }
        let mut proofreader = load_proofreader(&args)?;
        stage2_only(&mut proofreader, "短い文", SHORT, repeat)?;
        return stage2_only(&mut proofreader, "長い文", LONG, repeat);
    }
    println!("負荷（読み込み前）: {}", load_average());
    memory("読み込み前")?;
    let started = Instant::now();
    let mut proofreader = load_proofreader(&args)?;
    println!(
        "読み込み: 合計 {:.0} ms / {:?}",
        started.elapsed().as_secs_f64() * 1000.0,
        proofreader.load_timings()
    );
    memory("読み込み後")?;
    if !proofreader.has_stage2() {
        println!("段階2 を読み込んでいない（--no-q）。以下は段階1 だけの計測（段階2 の時間は 0）");
    }
    let short = run_series(&mut proofreader, SHORT, repeat)?;
    summarize("短い文", SHORT, &short);
    memory("短い文の後")?;
    let long = run_series(&mut proofreader, LONG, repeat)?;
    summarize("長い文", LONG, &long);
    memory("長い文の後")?;
    let romaji = run_series(&mut proofreader, ROMAJI_PARAGRAPH, repeat)?;
    summarize("英字の跡のある段落", ROMAJI_PARAGRAPH, &romaji);
    println!("  直した後: {}", romaji.outputs.first().cloned().unwrap_or_default());
    memory("英字の跡のある段落の後")?;
    let again = run_series(&mut proofreader, LONG, repeat)?;
    summarize("長い文（もう一度）", LONG, &again);
    let identical = long
        .outputs
        .iter()
        .chain(&again.outputs)
        .all(|out| *out == long.outputs[0]);
    println!("同じ入力の {} 回の出力がすべて同じ: {identical}", repeat * 2);
    memory("繰り返しの後")?;
    println!("負荷（計測後）: {}", load_average());
    Ok(())
}
