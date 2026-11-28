//! 判定役の採点（方式Q の別のコンテキストでの行の対数確率）を、Python の `SarashinaScorer` の点数
//! （tests/fixtures/romaji_full_judge_scores.json。tools/export_romaji_full_judge_scores.py が書き出す）と比べる。
//! 重みと辞書が要るので、普通の `cargo test` では動かさない（`#[ignore]`）。
//!
//! ```sh
//! cargo test --release -p nogoji-model --test judge_scores -- --ignored --nocapture
//! ```
//!
//! 場所は環境変数で変えられる（省くとリポジトリの models/ と eval/.venv の辞書）:
//! `NOGOJI_ZENZ_MODEL` / `NOGOJI_Q_MODEL` / `NOGOJI_SUDACHI_DICT`。点数は Metal の計算で少しずれるので、
//! 差 `SCORE_TOLERANCE` まで許す（ビット単位では同じにならない）。
//!
//! 2026-11-26 の測り（Python の llama-cpp-python 0.3.30 は ggml 0.15.1、Rust の llama-cpp-sys-2 0.1.161 は ggml 0.26.0）:
//! - Rust の採点は、短い行の後ろに印を足して 32 トークン以上にしてから評価する（score.rs の `MIN_SCORE_TOKENS`。
//!   足さないと、16 トークン以下のバッチで計算の道筋が変わり、dev の行で Python と 4〜5 ずれた）
//! - 同じく足して評価した Python の点数（log_prob_padded）とは、差 1e-11 程度で一致する（`SCORE_TOLERANCE`）
//! - 足さない Python の点数（log_prob。`SarashinaScorer.score` そのもの）とは、最大 1.4e-2 ずれる。Python どうしでも、
//!   足すかどうかで同じだけ変わる（llama.cpp の短いバッチの計算の違い）。この差は `PLAIN_TOLERANCE` まで許す

use std::path::PathBuf;

use nogoji_model::romaji::RomajiSettings;
use nogoji_model::romaji_full::VerdictCounts;
use nogoji_model::{JudgeStatus, ModelError, Proofreader, ProofreaderConfig};
use serde_json::Value;

const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const SCORES: &str = include_str!("fixtures/romaji_full_judge_scores.json");
/// 行の点数（合計の対数確率）の差の上限（同じ形で評価した Python の点数 log_prob_padded と比べる）
const SCORE_TOLERANCE: f64 = 1e-3;
/// `SarashinaScorer.score` そのもの（短い行を足さずに評価）との差の上限。Python どうしの違いと同じ大きさ
const PLAIN_TOLERANCE: f64 = 2e-2;

fn path_from_env(name: &str, default: &str) -> PathBuf {
    std::env::var(name)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(REPO_ROOT).join(default))
}

fn load() -> Proofreader {
    load_with(|_| {})
}

fn load_with(adjust: impl FnOnce(&mut ProofreaderConfig)) -> Proofreader {
    let mut config = ProofreaderConfig::new(
        path_from_env("NOGOJI_ZENZ_MODEL", "models/zenz/zenz-v3.2-small-Q5_K_M.gguf"),
        path_from_env("NOGOJI_Q_MODEL", "models/nogoji-proofread-v1-Q8_0.gguf"),
        path_from_env(
            "NOGOJI_SUDACHI_DICT",
            "eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic",
        ),
    );
    adjust(&mut config);
    Proofreader::load(&config).expect("モデルと辞書を読み込めない（場所は環境変数で渡す）")
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn line_scores_match_python_within_the_tolerance() {
    let record: Value = serde_json::from_str(SCORES).expect("記録の JSON");
    let mut proofreader = load();
    let (mut worst, mut worst_plain) = (0.0f64, 0.0f64);
    for row in record["rows"].as_array().expect("rows") {
        let line = row["line"].as_str().expect("行");
        let found = proofreader.score_line(line).expect("段階2 のモデルを読み込んである");
        if row.get("error").is_some() {
            // 空の行と、コンテキストに入らない行は採点できない（判定役では「点数なし」）
            assert!(
                matches!(found, Err(ModelError::EmptyPrompt | ModelError::ContextOverflow { .. })),
                "{found:?}"
            );
            continue;
        }
        let score = found.expect("採点できる");
        assert_eq!(Some(score.tokens as u64), row["tokens"].as_u64(), "トークン数");
        assert_eq!(Some(score.chars as u64), row["chars"].as_u64(), "字数");
        let diff = (score.log_prob - row["log_prob_padded"].as_f64().expect("点数")).abs();
        let plain = (score.log_prob - row["log_prob"].as_f64().expect("点数")).abs();
        println!("tokens={:3} diff={diff:.2e} plain={plain:.2e}", score.tokens);
        worst = worst.max(diff);
        worst_plain = worst_plain.max(plain);
    }
    println!("最大の差: 同じ形 {worst:.3e} / SarashinaScorer そのもの {worst_plain:.3e}");
    assert!(
        worst <= SCORE_TOLERANCE,
        "行の点数の差 {worst} が {SCORE_TOLERANCE} を超える"
    );
    assert!(
        worst_plain <= PLAIN_TOLERANCE,
        "行の点数の差 {worst_plain} が {PLAIN_TOLERANCE} を超える"
    );
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn scoring_does_not_change_the_stage2_output() {
    let mut proofreader = load();
    let never = std::sync::atomic::AtomicBool::new(false);
    let text = "来週の打ち合わせの資料を用意しまづ。";
    let before = proofreader.stage2(text, &never).expect("段階2");
    proofreader
        .score_line("haha same")
        .expect("段階2 のモデル")
        .expect("採点");
    let after = proofreader.stage2(text, &never).expect("段階2");
    assert_eq!(before, after);
}

/// 全文ローマ字の段階の出力（判定役の後）と、veto の数（app/TESTING.md の 4.12.3 の文）。
fn full_romaji(proofreader: &mut Proofreader, text: &str) -> (String, usize, bool) {
    let never = std::sync::atomic::AtomicBool::new(false);
    let result = proofreader.proofread(text, &never).expect("校閲");
    let full = result.romaji_full.expect("全文ローマ字の段階を通す");
    let vetoes = VerdictCounts::of(&full.records).veto;
    (full.text, vetoes, result.timings.romaji_judge_ms.is_some())
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn the_judge_runs_in_the_app_pipeline_only_with_stage2() {
    let mut proofreader = load();
    assert_eq!(proofreader.romaji_judge(), JudgeStatus::Ready);
    let (text, vetoes, judged) = full_romaji(&mut proofreader, "haha same");
    assert_eq!((text.as_str(), vetoes, judged), ("haha same", 1, true));
    for line in ["Chromemo Safari mo ugokanai", "no worries mate", "node --version"] {
        let (text, vetoes, _) = full_romaji(&mut proofreader, line);
        println!("段階2 あり: {line:?} → {text:?} veto={vetoes}");
    }
    let mut stage1_only = load_with(|config| config.q_model = None);
    assert_eq!(stage1_only.romaji_judge(), JudgeStatus::NotLoaded);
    let (text, vetoes, judged) = full_romaji(&mut stage1_only, "haha same");
    assert_eq!((vetoes, judged), (0, false));
    println!("段階2 なし: \"haha same\" → {text:?}");
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn with_romaji_off_the_scoring_context_is_still_made_for_stage2_but_no_judge_runs() {
    // 採点のコンテキストは、段階2 の変更を採点で戻す処理（score_gate）のために、romaji 段階がオフでも作る
    let mut proofreader = load_with(|config| config.romaji = RomajiSettings { enabled: false });
    assert!(proofreader.has_stage2());
    assert_eq!(proofreader.romaji_judge(), JudgeStatus::Ready);
    assert!(proofreader.score_line("haha same").is_some());
    let never = std::sync::atomic::AtomicBool::new(false);
    let result = proofreader.proofread("haha same", &never).expect("校閲");
    assert!(result.romaji_full.is_none());
    assert_eq!(result.timings.romaji_judge_ms, None);
    assert!(result.stage2_ran());
    assert!(result.score_gate.is_some());
    assert!(result.timings.score_gate_ms.is_some());
}
