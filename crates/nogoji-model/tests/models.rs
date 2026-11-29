//! 実際のモデルを読み込む試験。重みと辞書が要るので、普通の `cargo test` では動かさない（`#[ignore]`）。
//!
//! ```sh
//! cargo test --release -p nogoji-model --test models -- --ignored --test-threads 1
//! ```
//!
//! 場所は環境変数で変えられる（省くとリポジトリの models/ と eval/.venv の辞書）:
//! `NOGOJI_ZENZ_MODEL` / `NOGOJI_Q_MODEL` / `NOGOJI_SUDACHI_DICT`。
//! 文はこの試験のために作ったもの。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use nogoji_model::split_kanji::SplitKanjiIndexStatus;
use nogoji_model::{
    LoadError, ProofreadError, Proofreader, ProofreaderConfig, SkipReason, SkippedLine, Stage1Settings,
};

const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn path_from_env(name: &str, default: &str) -> PathBuf {
    std::env::var(name)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(REPO_ROOT).join(default))
}

fn load() -> Proofreader {
    load_with(|_| {})
}

fn config() -> ProofreaderConfig {
    ProofreaderConfig::new(
        path_from_env("NOGOJI_ZENZ_MODEL", "models/zenz/zenz-v3.2-small-Q5_K_M.gguf"),
        path_from_env("NOGOJI_Q_MODEL", "models/nogoji-proofread-v1-Q8_0.gguf"),
        path_from_env(
            "NOGOJI_SUDACHI_DICT",
            "eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic",
        ),
    )
}

fn load_with(adjust: impl FnOnce(&mut ProofreaderConfig)) -> Proofreader {
    let mut config = config();
    adjust(&mut config);
    Proofreader::load(&config).expect("モデルと辞書を読み込めない（場所は環境変数で渡す）")
}

const TEXT: &str = "来週の打ち合わせの資料を用意しまづ。\n\n場所は三階の会議室です。";

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn repeated_calls_on_one_context_give_identical_results() {
    let mut proofreader = load();
    let never = AtomicBool::new(false);
    let first = proofreader.proofread(TEXT, &never).expect("校閲");
    for _ in 0..5 {
        let again = proofreader.proofread(TEXT, &never).expect("校閲");
        assert_eq!(again.stage1, first.stage1);
        assert_eq!(again.stage2, first.stage2);
        assert_eq!(again.final_text, first.final_text);
    }
    // 空行と改行は残る
    assert_eq!(first.final_text.matches('\n').count(), 2);
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn cancellation_is_reported_and_the_context_stays_usable() {
    let mut proofreader = load();
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        proofreader.proofread(TEXT, &cancelled),
        Err(ProofreadError::Cancelled)
    ));
    let never = AtomicBool::new(false);
    assert!(proofreader.proofread(TEXT, &never).is_ok());
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn proofreader_runs_on_a_background_thread_and_can_be_cancelled_from_another() {
    let proofreader = load();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let long_text = TEXT.repeat(20);
    let worker = std::thread::spawn(move || {
        let mut proofreader = proofreader;
        proofreader.proofread(&long_text, &worker_cancel)
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    cancel.store(true, Ordering::Relaxed);
    let result = worker.join().expect("スレッドが panic した");
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn empty_and_symbol_only_inputs_pass_through() {
    let mut proofreader = load();
    let never = AtomicBool::new(false);
    for text in ["", "\n\n", "```\nlet x = 1;\n```", "!!!"] {
        let result = proofreader.proofread(text, &never).expect("校閲");
        assert_eq!(result.final_text, text);
    }
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn a_line_that_does_not_fit_the_context_is_kept_and_listed() {
    // コンテキストを小さくして、2行目だけが入らないようにする（指示文とテンプレートで約 60 トークン）
    let mut proofreader = load_with(|config| config.q.context_size = 160);
    let never = AtomicBool::new(false);
    let long_line = "長い行の中身です。".repeat(8);
    let text = format!("短い行でしまづ。\n{long_line}");
    let result = proofreader.proofread(&text, &never).expect("校閲");
    assert_eq!(
        result.unproofread_lines(),
        &[SkippedLine {
            line: 2,
            reason: SkipReason::TooLong
        }]
    );
    assert!(result.final_text.ends_with(&long_line));
    assert!(result.final_text.starts_with("短い行でします。"));
}

/// 段階1 だけで比べる例文の数（dev の一部）
const STAGE1_ONLY_ROWS: usize = 60;
/// そのうち、Python と比べる例文の下限（まとめた処理が直した例文は比べない）
const MIN_COMPARED_ROWS: usize = 50;

/// 段階1 の置き換えに、2語か3語をまとめて確かめる処理（Rust だけ）が採ったものがあるか。
fn changed_by_merged_pass(stage1: &nogoji_model::Stage1Output) -> bool {
    stage1.edits.iter().any(|edit| {
        stage1.merged_candidates.iter().any(|c| {
            (c.start, c.end) == (edit.start, edit.end) && c.alternative.as_deref() == Some(edit.after.as_str())
        })
    })
}

fn jsonl(relative: &str) -> Vec<serde_json::Value> {
    let path = PathBuf::from(REPO_ROOT).join(relative);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("JSON の行"))
        .collect()
}

#[test]
#[ignore = "zenz の重みと Sudachi の辞書、eval/outputs の Python の出力が要る"]
fn stage1_only_loads_without_the_q_model_and_matches_python_c_only() {
    // 方式Q を実在しない場所にした設定は、読み込みに失敗する（Q を読みに行く）
    let mut config = config();
    config.q_model = Some(PathBuf::from("/nonexistent/q-model.gguf"));
    config.q.context_size = 0;
    assert!(matches!(
        Proofreader::load(&config),
        Err(LoadError::MissingFile {
            what: "方式Q のモデル",
            ..
        })
    ));
    // 同じ設定から q_model だけを外すと読み込める（Q のファイルも、不正な Q の設定も見ない）
    config.q_model = None;
    // Python の C だけの出力と比べるので、romaji 段階は止める
    config.romaji = nogoji_model::romaji::RomajiSettings { enabled: false };
    let mut proofreader = Proofreader::load(&config).expect("段階1 だけで読み込める");
    assert!(!proofreader.has_stage2());
    let never = AtomicBool::new(false);
    assert!(matches!(
        proofreader.stage2("文", &never),
        Err(ProofreadError::Stage2Disabled)
    ));
    let python: std::collections::HashMap<String, String> =
        jsonl("eval/outputs/zenz-recheck-ime-dev__both-m3-noproper__nothink.jsonl")
            .into_iter()
            .map(|row| {
                (
                    row["id"].as_str().unwrap_or_default().to_string(),
                    row["output"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
    let items = jsonl("eval/datasets/ime_typical_dev.jsonl");
    let (mut same, mut changed, mut skipped) = (0, 0, 0);
    for item in items.iter().take(STAGE1_ONLY_ROWS) {
        let source = item["source"].as_str().expect("source");
        let result = proofreader.proofread(source, &never).expect("校閲");
        assert!(!result.stage2_ran() && result.outcome.is_none() && result.unproofread_lines().is_empty());
        assert_eq!(result.final_text, result.stage1.text);
        // 2語か3語をまとめて確かめる処理（Rust だけ）が直した例文は、Python と比べられないので数えるだけ
        if changed_by_merged_pass(&result.stage1) {
            skipped += 1;
            continue;
        }
        let expected = &python[item["id"].as_str().expect("id")];
        same += usize::from(&result.final_text == expected);
        changed += usize::from(result.final_text != source);
    }
    let compared = STAGE1_ONLY_ROWS - skipped;
    // 文は表示しない。件数だけ
    println!(
        "stage1-only: {same}/{compared} identical to Python C-only（段階1 が変えた例文 {changed}、\
         まとめた処理が直したので比べなかった例文 {skipped}）"
    );
    assert_eq!(same, compared);
    // まとめて比べないで済ませる（ほとんどを飛ばす）と、比べた意味がない
    assert!(compared >= MIN_COMPARED_ROWS, "比べた例文が {compared} しかない");
    assert!(changed > 0, "段階1 が何も変えない例文だけでは、比べた意味がない");
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn changing_the_threshold_after_loading_matches_a_run_loaded_with_it() {
    // 既定（3）で読み込んでから 2 に変えたものと、最初から 2 で読み込んだものを、typo-dev の全行で比べる
    let mut changed = load();
    assert_eq!(changed.stage1_settings(), Stage1Settings::default());
    let two = Stage1Settings::new(2.0).expect("閾値 2");
    changed.set_stage1_settings(two);
    let mut loaded = load_with(|config| config.stage1 = two);
    let never = AtomicBool::new(false);
    let items = jsonl("eval/datasets/typo_typical_dev.jsonl");
    let mut same = 0;
    for item in &items {
        let source = item["source"].as_str().expect("source");
        let a = changed.proofread(source, &never).expect("校閲");
        let b = loaded.proofread(source, &never).expect("校閲");
        same += usize::from(a.stage1.text == b.stage1.text && a.final_text == b.final_text);
    }
    // 文は表示しない。件数だけ
    println!(
        "threshold 2 after load: {same}/{} identical to loading with 2",
        items.len()
    );
    assert_eq!(same, items.len());
    assert_eq!(changed.stage1_settings().threshold(), 2.0);
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn the_romaji_stage_restores_a_dropped_vowel_and_keeps_an_english_word() {
    use nogoji_model::romaji::ROMAJI_THRESHOLD;
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    // 文はこの試験のために作ったもの（Python の test_romaji_fix.py の遅い試験と同じ文）
    let fixed = proofreader
        .romaji("昔はよくkわで遊んだ。", ROMAJI_THRESHOLD, &never)
        .expect("romaji");
    assert!(!fixed.text.contains('k'), "英字が残った");
    assert_eq!(fixed.edits.len(), 1);
    let kept = proofreader.romaji("Pythonで集計した。", 4.0, &never).expect("romaji");
    assert_eq!(kept.text, "Pythonで集計した。");
    // 校閲の流れでも直り、直した箇所が結果に入る
    let result = proofreader.proofread("昔はよくkわで遊んだ。", &never).expect("校閲");
    assert_eq!(result.romaji_edits().len(), 1);
    assert_eq!(result.final_text, fixed.text);
    // 取り消すと止まる
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        proofreader.romaji("昔はよくkわで遊んだ。", ROMAJI_THRESHOLD, &cancelled),
        Err(ProofreadError::Cancelled)
    ));
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn romaji_can_be_cancelled_from_another_thread_and_then_gives_the_same_output() {
    use nogoji_model::romaji::ROMAJI_THRESHOLD;
    // 文はこの試験のために作ったもの（英字の跡が4か所ある段落を3回つなげる）
    let paragraph = "資料は共有のDrivenoフォルダにあります。今週中にかkにんしてください。\
                     質問はSlackniまとめてください。議事録も読んでおいてくだsい。"
        .repeat(3);
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    let before = proofreader
        .romaji(&paragraph, ROMAJI_THRESHOLD, &never)
        .expect("romaji");
    assert!(!before.edits.is_empty());
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let text = paragraph.clone();
    let worker = std::thread::spawn(move || {
        let mut proofreader = proofreader;
        let result = proofreader.romaji(&text, ROMAJI_THRESHOLD, &worker_cancel);
        (proofreader, result)
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    cancel.store(true, Ordering::Relaxed);
    let (mut proofreader, result) = worker.join().expect("スレッドが panic した");
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    let after = proofreader
        .romaji(&paragraph, ROMAJI_THRESHOLD, &never)
        .expect("romaji");
    assert_eq!(after, before);
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn the_romaji_stage_follows_neighbouring_katakana() {
    use nogoji_model::romaji::ROMAJI_THRESHOLD;
    // 文はこの試験のために作ったもの（片仮名の規則。b9f04f8 の Python でも同じ出力になることを確かめた）
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    for (typed, expected) in [
        ("詳細はmールで送ります。", "詳細はメールで送ります。"),
        ("新しいパソkンを買った。", "新しいパソコンを買った。"),
        ("会議の後でテストsた。", "会議の後でテストした。"),
        ("カメrで写真を撮る。", "カメラで写真を撮る。"),
    ] {
        let output = proofreader.romaji(typed, ROMAJI_THRESHOLD, &never).expect("romaji");
        assert_eq!(output.text, expected);
    }
}

#[test]
#[ignore = "zenz の重みと Sudachi の辞書が要る"]
fn stage1_reconverts_two_single_kanji_words_together() {
    // 文はこの試験のために作ったもの。「会議」を同じ読みの「回義」と書くと、辞書にない並びなので Sudachi は
    // 「回」（カイ）と「義」（ギ）に割る。語ごとの確認では直らず、2語をまとめて確かめる処理（Rust だけ）で直る
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    let typed = proofreader.stage1("来週の回義に出ます。", &never).expect("段階1");
    assert_eq!(typed.text, "来週の会議に出ます。");
    assert_eq!(typed.edits.len(), 1);
    assert_eq!(
        (typed.edits[0].before.as_str(), typed.edits[0].after.as_str()),
        ("回義", "会議")
    );
    assert!(typed.edits[0].margin >= Stage1Settings::default().threshold());
    // 直したのは2語をまとめて確かめる処理（語ごとの確認ではない）
    assert_eq!(typed.merged_candidates.len(), 1);
    assert_eq!(typed.merged_candidates[0].original, "回義");
    assert_eq!(typed.merged_candidates[0].alternative.as_deref(), Some("会議"));
    // 正しい文は変えない
    let correct = proofreader.stage1("来週の会議に出ます。", &never).expect("段階1");
    assert_eq!(correct.text, "来週の会議に出ます。");
    assert!(correct.edits.is_empty());
}

#[test]
#[ignore = "zenz の重みと Sudachi の辞書が要る"]
fn stage1_reconverts_three_single_kanji_words_together() {
    // 文はこの試験のために作ったもの。3字の語を、同じ読みの1字ずつ3つで書いた文（例: 「冷蔵庫」→「例象個」）。
    // Sudachi は辞書にない並びを1字ずつに割る（例: 「例」（レイ）「象」（ゾウ）「個」（コ））。2語の組では、
    // どの2つを変えても辞書にない並びが残るので直らず、3語をまとめて確かめる処理（Rust だけ）で直る
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    for (typed, wrong, right) in [
        ("牛乳を例象個に入れた。", "例象個", "冷蔵庫"),
        ("私は字店社で学校へ行く。", "字店社", "自転車"),
        ("毎日線宅機を回す。", "線宅機", "洗濯機"),
        ("子供と有円地で遊んだ。", "有円地", "遊園地"),
    ] {
        let output = proofreader.stage1(typed, &never).expect("段階1");
        assert_eq!(output.text, typed.replace(wrong, right));
        assert_eq!(output.edits.len(), 1);
        assert_eq!(
            (output.edits[0].before.as_str(), output.edits[0].after.as_str()),
            (wrong, right)
        );
        assert!(output.edits[0].margin >= Stage1Settings::default().threshold());
        // 直したのはまとめて確かめる処理で、まとめたのは3語（語ごとの記録が3つ入る範囲）
        assert!(changed_by_merged_pass(&output));
        let edit = &output.edits[0];
        let words = output
            .candidates
            .iter()
            .filter(|c| edit.start <= c.start && c.end <= edit.end)
            .count();
        assert_eq!(words, 3);
        // 正しい文は変えない
        let correct = typed.replace(wrong, right);
        let unchanged = proofreader.stage1(&correct, &never).expect("段階1");
        assert_eq!(unchanged.text, correct);
        assert!(unchanged.edits.is_empty());
    }
}

#[test]
#[ignore = "zenz の重みと Sudachi の辞書が要る"]
fn stage1_converts_a_word_left_half_in_katakana_after_an_input_mode_switch() {
    // 文はこの試験のために作ったもの。語を打つ途中で入力が平仮名から片仮名に切り替わり、変換されずに残った文。
    // 混ざった並びを読みに戻して変換し直す処理（Rust だけ）で直る
    let mut proofreader = load_with(|config| config.q_model = None);
    let never = AtomicBool::new(false);
    for (typed, expected, mixed, converted) in [
        (
            "来月のよやクを取りました。",
            "来月の予約を取りました。",
            "よやク",
            "予約",
        ),
        (
            "午後に会社でせつメイする予定です。",
            "午後に会社で説明する予定です。",
            "せつメイ",
            "説明",
        ),
    ] {
        let output = proofreader.stage1(typed, &never).expect("段階1");
        assert_eq!(output.text, expected, "{typed}");
        assert_eq!(output.edits.len(), 1, "{typed}");
        // 前に付ける平仮名の長さは、余裕のいちばん大きいものを選ぶ（前の助詞を含めた「のよやク」→「の予約」でもよい）
        let edit = &output.edits[0];
        assert!(
            edit.before.ends_with(mixed) && edit.after.ends_with(converted),
            "{edit:?}"
        );
        let checked = output.mixed_kana_candidates.iter().any(|c| c.original == edit.before);
        assert!(checked, "混ざった並びを確かめる処理が直した");
        // 直した文は、もう変えない
        let again = proofreader.stage1(expected, &never).expect("段階1");
        assert_eq!(again.text, expected);
    }
}

#[test]
#[ignore = "zenz の重みと Sudachi の辞書が要る"]
fn stage1_keeps_katakana_written_on_purpose_after_hiragana() {
    // 文はこの試験のために作ったもの。平仮名の後に片仮名が続くが、片仮名で書くのが正しい文（外来語・人名・
    // 擬態語・わざと片仮名にする書き方・文末の片仮名の助詞）と、平仮名だけ・片仮名だけの文
    // 強め（閾値 2）でも変えない
    let mut proofreader = load_with(|config| {
        config.q_model = None;
        config.stage1 = Stage1Settings::new(2.0).expect("閾値");
    });
    let never = AtomicBool::new(false);
    let texts = [
        "あとでちょっとメモしておきます。",
        "さっきスマホで地図を見た。",
        "きのうはタナカさんと話した。",
        "発表の前は胸がドキドキする。",
        "今月のおススメはこの本です。",
        "それはかわいいネ。",
        "きょうはいいてんきだね。",
        "コーヒーをテイクアウトする。",
        // 漢字でも書ける和語を、わざと片仮名で書いた語（片仮名だけの語は変えない）
        "このクルマは新しい。",
        "あのヒトは先生だ。",
        "かわいいネコがいる。",
        "いえのカギをなくした。",
        "あたらしいメガネを買った。",
        "きのうケガをした。",
        // 「お」＋わざと片仮名にした語、強調や話し言葉の片仮名、文末の片仮名、外来語・人名
        "おカネの話。",
        "おトク情報です。",
        "おナカが痛い。",
        "おフロに入る。",
        "それはかっこイイ。",
        "きもちイイ。",
        "そうかナ。",
        "だよネ。",
        "かわいいネ。",
        "あのビルの前。",
        "きのうはタケさんと話した。",
        "めっちゃウマい。",
        "ほんとにムリ。",
        "それはダメだよ。",
        "すごくイイ感じ。",
        "まさかのドタキャンだ。",
        "いまはヒマです。",
    ];
    let changed: Vec<(&str, String)> = texts
        .into_iter()
        .map(|text| (text, proofreader.stage1(text, &never).expect("段階1").text))
        .filter(|(text, output)| text != output)
        .collect();
    assert!(changed.is_empty(), "{changed:?}");
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn the_score_gate_keeps_correct_stage2_fixes() {
    // 文はこの試験のために作ったもの（打ち間違いの直しの例）。段階2 の直しは行の対数確率を大きく上げるので、
    // 採点で戻す処理（score_gate。Rust だけ）は戻さない（2026-11-28 の測りで、上げ幅はどちらも +10 以上）。
    // 正しい文の仮名を段階2 が書き換え、上げ幅が +2 未満になる文は、作った文 84 個では見つからなかった
    let mut proofreader = load();
    let never = AtomicBool::new(false);
    for (typed, expected) in [
        (
            "お忙しいところありがとうごさいます。",
            "お忙しいところありがとうございます。",
        ),
        ("今日わ朝から雨が降っています。", "今日は朝から雨が降っています。"),
    ] {
        let result = proofreader.proofread(typed, &never).expect("校閲");
        assert_eq!(result.final_text, expected);
        let gate = result.score_gate.expect("段階2 を通すときは、採点で戻す処理も通す");
        assert_eq!((gate.scored_lines, gate.reverted_lines, gate.unscored_lines), (1, 0, 0));
        assert!(result
            .reverted()
            .iter()
            .all(|r| r.reason != nogoji_core::RevertReason::LowScoreGain));
    }
}

#[test]
#[ignore = "モデルの重みと Sudachi の辞書が要る"]
fn the_split_kanji_pass_rejoins_a_word_converted_one_kanji_at_a_time() {
    // 文はこの試験のために作ったもの。「冷蔵庫」の読みを れい|ぞう|こ と区切って変換すると、関係のない1字の漢字が並ぶ
    // （例象個）。段階1 の最初の処理（split_kanji。Rust だけ）が、読みをつないで変換し直し、採点で決めて直す。
    // （「十分」は使えない。Sudachi は「十分」だけを分けると「十」を辞書にない語にするので、候補にならない。試作と同じ）
    let mut proofreader = load();
    assert!(
        proofreader.load_timings().split_kanji_index_ms > 0.0,
        "採点できるときは索引を作る"
    );
    // 索引の中身（SudachiDict core 20261015 では、語の読み 643,614 個・読みのある漢字 4,393 字）
    match proofreader.split_kanji_index() {
        SplitKanjiIndexStatus::Built { words, chars } => assert!(words > 600_000 && chars > 4_000, "{words} {chars}"),
        other => panic!("索引を作れていない: {other:?}"),
    }
    let never = AtomicBool::new(false);
    let typed = "牛乳を例象個に入れた。";
    let result = proofreader.proofread(typed, &never).expect("校閲");
    let stats = result.split_kanji.stats;
    assert_eq!((stats.unavailable, stats.spans, stats.replaced), (0, 1, 1), "{stats:?}");
    let edit = &result.split_kanji.edits[0];
    assert_eq!((edit.before.as_str(), edit.after.as_str()), ("例象個", "冷蔵庫"));
    assert!(edit.margin >= nogoji_model::split_kanji::MIN_SPLIT_KANJI_GAIN);
    assert_eq!(result.stage1.text, "牛乳を冷蔵庫に入れた。");
    assert!(result.timings.split_kanji_ms.is_some());
    // 正しい文の、1字ずつに割れる漢字の並びは変えない
    for correct in ["牛乳を冷蔵庫に入れた。", "駅から東西南北に道が延びている。"] {
        let result = proofreader.proofread(correct, &never).expect("校閲");
        assert!(
            result.split_kanji.edits.is_empty(),
            "{correct}: {:?}",
            result.split_kanji.stats
        );
    }
    // 段階1 だけの設定（採点がない）では通さない
    let mut stage1_only = load_with(|config| config.q_model = None);
    let result = stage1_only.proofread(typed, &never).expect("校閲");
    assert_eq!(result.split_kanji.stats.unavailable, 1);
    assert_eq!(stage1_only.split_kanji_index(), SplitKanjiIndexStatus::NotBuilt);
}
