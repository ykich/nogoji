//! Runs the real models headlessly. Needs the files; run with
//! `NOGOJI_TEST_ZENZ=... NOGOJI_TEST_Q=... NOGOJI_TEST_DICT=...
//!  cargo test model_probe -- --ignored --nocapture --test-threads 1`.
//! The sentences are the ones written for TESTING.md (4.9).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use nogoji_model::romaji::RomajiSettings;

use super::load::load_backend;
use super::serve::run;
use super::{Backend, LoadSpec};
use crate::config::{ModelSettings, DEFAULT_KANA_STYLE};
use crate::diffview;
use crate::strength::Strength;
use crate::transform::char_count;

const SENTENCES: [&str; 7] = [
    "以外と早く終わりました。",
    "明日の会義には全員が出席します。",
    "よろしくおねがいしmす。",
    "明日はやすみでsう。",
    "それ、めっちゃええやん。",
    "今日はしんどいけん、早う帰るわ。",
    "資料は共有フォルダに置いてあります。",
];
const LONG: &str = "先週から新しいプロジェクトの準備を進めています。まず関係する部署に連絡して、必要な資料を集めました。次に、作業の順番を決めるために、短い打ち合わせを何度か開きました。来週には全体の計画をまとめて、責任者に確認してもらう予定です。いtもご協力いただき、ありがとうございます。なお、資料の最新版は共有フォルダに置いてあります。古い版とまちがえないように、ファイル名の日付を確かめてから開いてください。今後ともよろしくおねがいしmす。";
const CANCEL_OFFSETS_MS: [u64; 5] = [10, 150, 400, 900, 1_500];

fn spec(stage2_enabled: bool) -> Option<LoadSpec> {
    let var = |name| std::env::var(name).ok().map(PathBuf::from);
    Some(LoadSpec {
        models: ModelSettings {
            zenz_model: var("NOGOJI_TEST_ZENZ")?,
            q_model: var("NOGOJI_TEST_Q")?,
            sudachi_dict: var("NOGOJI_TEST_DICT")?,
            stage2_enabled,
            romaji_enabled: true,
            gpu_enabled: true,
        },
        strength: Strength::default(),
        config_file: PathBuf::from("/dev/null"),
        user_words_file: PathBuf::from("/dev/null"),
        demo: false,
    })
}

fn sentences(backend: &mut Backend, label: &str) {
    let never = AtomicBool::new(false);
    // Extra sentences to try, separated by `|` (NOGOJI_TEST_EXTRA).
    let extra = std::env::var("NOGOJI_TEST_EXTRA").unwrap_or_default();
    let extra: Vec<&str> = extra.split('|').filter(|text| !text.is_empty()).collect();
    for text in SENTENCES.iter().copied().chain(extra) {
        let Ok(result) = run(
            backend,
            text,
            &never,
            Strength::default(),
            DEFAULT_KANA_STYLE,
        ) else {
            panic!("proofread failed");
        };
        let changed = diffview::prepare(text, &result.text, &result.unproofread).changed;
        println!("[{label}] {text} -> {} (changed={changed})", result.text);
    }
}

fn cancel_latency(backend: &mut Backend) {
    for offset in CANCEL_OFFSETS_MS {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let setter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(offset));
            flag.store(true, Ordering::Relaxed);
            Instant::now()
        });
        let finished = run(
            backend,
            LONG,
            &cancel,
            Strength::default(),
            DEFAULT_KANA_STYLE,
        )
        .is_ok();
        let returned = Instant::now();
        let Ok(set_at) = setter.join() else {
            panic!("setter thread panicked");
        };
        let latency = returned.saturating_duration_since(set_at);
        println!(
            "cancel at {offset} ms: finished={finished} latency_ms={}",
            latency.as_millis()
        );
    }
}

/// Prints each sentence of `NOGOJI_TEST_EXTRA` (split by `|`) under both
/// strengths, to find self-written examples for TESTING.md.
#[test]
#[ignore = "needs the model files"]
fn strength_probe() {
    let Some(full) = spec(true) else {
        println!("NOGOJI_TEST_* not set; skipped");
        return;
    };
    let Ok(mut backend) = load_backend(&full) else {
        panic!("load failed");
    };
    let never = AtomicBool::new(false);
    let extra = std::env::var("NOGOJI_TEST_EXTRA").unwrap_or_default();
    for text in extra.split('|').filter(|text| !text.is_empty()) {
        let mut outputs = Vec::new();
        for strength in [Strength::Conservative, Strength::Strong] {
            let Ok(result) = run(&mut backend, text, &never, strength, DEFAULT_KANA_STYLE) else {
                panic!("proofread failed");
            };
            outputs.push(result.text);
        }
        let differs = if outputs[0] == outputs[1] {
            "same"
        } else {
            "DIFFERS"
        };
        println!(
            "[{differs}] {text} | conservative: {} | strong: {}",
            outputs[0], outputs[1]
        );
    }
}

/// 「ひらがなで書くのがふつうの語を、ひらがなにする」 with the real models:
/// on by default, off and on again without reloading, and the same with
/// both strengths.
#[test]
#[ignore = "needs the model files"]
fn kana_style_probe() {
    const TEXT: &str = "資料は殆ど読んだので、明日迄に送って下さい。";
    const KANA: [&str; 3] = ["ほとんど", "まで", "ください"];
    let Some(spec) = spec(true) else {
        panic!("set NOGOJI_TEST_ZENZ, NOGOJI_TEST_Q and NOGOJI_TEST_DICT");
    };
    let Ok(mut backend) = load_backend(&spec) else {
        panic!("load failed");
    };
    let never = AtomicBool::new(false);
    for strength in [Strength::Conservative, Strength::Strong] {
        for enabled in [true, false, true] {
            let Ok(result) = run(&mut backend, TEXT, &never, strength, enabled) else {
                panic!("proofread failed");
            };
            println!(
                "[{} kana_style={enabled}] {}",
                strength.as_str(),
                result.text
            );
            for word in KANA {
                assert_eq!(result.text.contains(word), enabled, "{word}");
            }
        }
    }
}

/// Romaji typos (TESTING.md 4.12) with the romaji stage on and off, and
/// the time for Latin-heavy lines (code, URLs).
#[test]
#[ignore = "needs the model files"]
fn romaji_probe() {
    const TYPOS: [&str; 3] = [
        "詳細はmールで送ります。",
        "新しいパソkンを買った。",
        "資料はDrivenoフォルダにある。",
    ];
    const LATIN_HEAVY: &str = "設定は https://example.com/docs/setup?lang=ja を見て、`cargo build --release` と `pnpm tauri dev` を実行します。ログは /var/log/app.log に出ます。";
    let extra = std::env::var("NOGOJI_TEST_EXTRA").unwrap_or_default();
    let extra: Vec<&str> = extra.split('|').filter(|text| !text.is_empty()).collect();
    for stage2 in [true, false] {
        let Some(spec) = spec(stage2) else {
            println!("NOGOJI_TEST_* not set; skipped");
            return;
        };
        println!("--- stage2_enabled={stage2}");
        romaji_on_and_off(&spec, &TYPOS, LATIN_HEAVY, &extra);
    }
}

fn romaji_on_and_off(spec: &LoadSpec, typos: &[&str], latin_heavy: &str, extra: &[&str]) {
    let Ok(mut backend) = load_backend(spec) else {
        panic!("load failed");
    };
    let never = AtomicBool::new(false);
    for enabled in [true, false] {
        if let Backend::Model(proofreader) = &mut backend {
            proofreader.set_romaji_settings(RomajiSettings { enabled });
        }
        for text in typos
            .iter()
            .copied()
            .chain([latin_heavy])
            .chain(extra.iter().copied())
        {
            let started = Instant::now();
            let Ok(result) = run(
                &mut backend,
                text,
                &never,
                Strength::default(),
                DEFAULT_KANA_STYLE,
            ) else {
                panic!("proofread failed");
            };
            println!(
                "[romaji={enabled}] {} ms | {text} -> {} | romaji: {:?}",
                started.elapsed().as_millis(),
                result.text,
                result.romaji
            );
        }
    }
}

#[test]
#[ignore = "needs the model files"]
fn model_probe() {
    let Some(full) = spec(true) else {
        println!("NOGOJI_TEST_* not set; skipped");
        return;
    };
    let Ok(mut backend) = load_backend(&full) else {
        panic!("load failed");
    };
    sentences(&mut backend, "full");
    let never = AtomicBool::new(false);
    for _ in 0..3 {
        let started = Instant::now();
        assert!(run(
            &mut backend,
            LONG,
            &never,
            Strength::default(),
            DEFAULT_KANA_STYLE
        )
        .is_ok());
        println!(
            "long ({} chars): {} ms",
            char_count(LONG),
            started.elapsed().as_millis()
        );
    }
    cancel_latency(&mut backend);
    drop(backend);
    let Some(stage1) = spec(false) else { return };
    let Ok(mut backend) = load_backend(&stage1) else {
        panic!("stage1 load failed");
    };
    sentences(&mut backend, "stage1");
}
