//! 段取り（段階1・段階2・絞り込み）を、偽物のモデルで確かめる。モデルの重みも辞書も要らない。

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use common::{FakeAnalyzer, FakeGenerator, FakeZenz};
use nogoji_core::{SplitMode, Stage2Status};
use nogoji_model::pipeline::{proofread, proofread_stage1_only, proofread_with, proofread_with_settings};
use nogoji_model::q_format::Q_SYSTEM_PROMPT;
use nogoji_model::stage1::{find_targets, run_stage1, run_stage1_with_settings, Stage1Settings};
use nogoji_model::stage2::{run_stage2, SkipReason, SkippedLine};
use nogoji_model::Analyzer;
use nogoji_model::{FinishReason, ProofreadError};
use nogoji_model::{Pipeline, SettingsError};

const WORDS: &[(&str, &str)] = &[("意外", "イガイ"), ("以外", "イガイ"), ("と", "ト"), ("寒い", "サムイ")];
const SENTENCE: &str = "意外と寒い。";
const FIXED: &str = "以外と寒い。";

/// 「意外」を「以外」に直したくなる zenz。語単位の余裕は 4、文単位の余裕は `sentence_gain`。
fn zenz_preferring_swap(sentence_gain: f64) -> FakeZenz {
    let mut scores = HashMap::new();
    scores.insert("意外".to_string(), -5.0);
    scores.insert(SENTENCE.to_string(), -10.0);
    scores.insert(FIXED.to_string(), -10.0 + sentence_gain);
    let mut beams = HashMap::new();
    beams.insert(
        "イガイ".to_string(),
        vec![("以外".to_string(), -1.0), ("意外".to_string(), -5.0)],
    );
    FakeZenz {
        scores,
        beams,
        ..FakeZenz::default()
    }
}

fn never_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn stage1_replaces_a_same_reading_kanji_word_when_both_margins_reach_three() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert_eq!(output.edits.len(), 1);
    assert_eq!((output.edits[0].start, output.edits[0].end), (0, 2));
    assert_eq!(output.edits[0].margin, 4.0);
    // 語のプロンプトは右文脈つき、文のプロンプトは文全体の読み
    let prompts = zenz.prompts.borrow();
    assert_eq!(prompts[0], "\u{ee07}と寒い。\u{ee00}イガイ\u{ee01}");
    assert!(prompts.contains(&"\u{ee00}イガイトサムイ。\u{ee01}".to_string()));
}

#[test]
fn stage1_keeps_the_word_when_the_sentence_margin_is_below_three() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.9999);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert_eq!(output.candidates[0].sentence_margin, Some(2.9999));
}

#[test]
fn stage1_rounds_margins_to_four_decimals_before_comparing() {
    // 2.99996 は 4 桁に丸めると 3.0 なので、Python と同じく採用する
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.99996);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
}

#[test]
fn stage1_skips_proper_nouns() {
    let analyzer = FakeAnalyzer::new(&WORDS[1..]).with_proper_noun("意外", "イガイ");
    let mut zenz = zenz_preferring_swap(4.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.text, SENTENCE);
    assert!(output.candidates[0].proper_noun);
}

#[test]
fn stage1_does_not_look_inside_inline_code() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let text = "`意外`と寒い。";
    let output = run_stage1(&mut zenz, &analyzer, text, &never_cancel()).expect("段階1");
    assert_eq!(output.text, text);
    assert!(output.candidates.iter().all(|c| c.original != "意外"));
}

#[test]
fn stage1_does_not_search_words_whose_margin_cannot_reach_three() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut scores = HashMap::new();
    scores.insert("意外".to_string(), -2.9);
    let mut zenz = FakeZenz {
        scores,
        ..FakeZenz::default()
    };
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    // 「意外」と「寒い」の採点が1回ずつだけ（ビーム探索はしない）
    assert_eq!(zenz.prompts.borrow().len(), 2);
    assert_eq!(output.candidates[0].original_logprob, Some(-2.9));
}

#[test]
fn stage1_skips_a_word_that_does_not_fit_and_goes_on() {
    let analyzer = FakeAnalyzer::new(&[("意外", "イガイ"), ("と", "ト"), ("寒い", "サムイ"), ("以外", "イガイ")]);
    let mut zenz = zenz_preferring_swap(4.0);
    zenz.overflow_readings.push("イガイ".to_string());
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert!(output.candidates[0].skipped);
    assert_eq!(output.candidates[1].original, "寒い");
    assert_eq!(output.text, SENTENCE);
}

#[test]
fn stage1_rejects_a_swap_that_changes_the_reading_of_the_text() {
    // 「以外」の読みを別にすると、置き換えた文の読みが変わる
    let analyzer = FakeAnalyzer::new(&[("意外", "イガイ"), ("以外", "イゲ"), ("と", "ト"), ("寒い", "サムイ")]);
    let mut zenz = zenz_preferring_swap(4.0);
    let output = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(output.candidates[0].same_reading, Some(false));
    assert_eq!(output.text, SENTENCE);
}

#[test]
fn stage1_stops_when_cancelled() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let cancel = AtomicBool::new(true);
    let result = run_stage1(&mut zenz, &analyzer, SENTENCE, &cancel);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

#[test]
fn stage2_sends_each_line_and_keeps_newlines_and_outer_spaces() {
    let mut generator = FakeGenerator::new(|line: &str| format!(" {}\n", line.replace("てすと", "テスト")));
    let text = "  一行目のてすと\n\n二行目\r\n";
    let output = run_stage2(&mut generator, text, SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "  一行目のテスト\n\n二行目\r\n");
    assert_eq!(output.split_count, 2);
    assert_eq!(output.prompt_tokens, 14);
    // 上限は int(文字数 × 1.5) + 64
    assert_eq!(generator.max_tokens_seen, vec![74, 68]);
    assert_eq!(
        generator.prompts_seen[1],
        format!("<|system|>{Q_SYSTEM_PROMPT}</s><|user|>二行目</s><|assistant|>")
    );
}

#[test]
fn stage2_reports_length_when_any_line_was_cut_off() {
    let mut generator = FakeGenerator::new(|line: &str| line.to_string());
    generator.finish = FinishReason::Length;
    let output = run_stage2(&mut generator, "一\n二", SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.finish_reason, FinishReason::Length);
}

#[test]
fn stage2_strips_a_trailing_eos_mark_left_as_text() {
    let mut generator = FakeGenerator::new(|line: &str| format!("{line}</s>\n"));
    let output = run_stage2(&mut generator, "文です", SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "文です");
    assert!(output.eos_stripped);
}

#[test]
fn stage2_keeps_a_line_whose_output_is_empty_and_lists_it() {
    let mut generator = FakeGenerator::new(|line: &str| {
        if line == "一行目" {
            " \n".to_string()
        } else {
            line.replace("てすと", "テスト")
        }
    });
    let output = run_stage2(
        &mut generator,
        "一行目\n二行目のてすと",
        SplitMode::Lines,
        &never_cancel(),
    )
    .expect("段階2");
    assert_eq!(output.text, "一行目\n二行目のテスト");
    assert_eq!(
        output.skipped_lines,
        vec![SkippedLine {
            line: 1,
            reason: SkipReason::EmptyOutput
        }]
    );
}

#[test]
fn stage2_keeps_a_line_that_does_not_fit_the_context_and_lists_it() {
    let mut generator = FakeGenerator::new(|line: &str| line.replace("てすと", "テスト"));
    generator.overflow_inputs.push("とても長い行".to_string());
    let text = "てすと\r\n\nとても長い行\n最後のてすと";
    let output = run_stage2(&mut generator, text, SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "テスト\r\n\nとても長い行\n最後のテスト");
    // 行番号は 1 から。CRLF も空行も1行と数える
    assert_eq!(
        output.skipped_lines,
        vec![SkippedLine {
            line: 3,
            reason: SkipReason::TooLong
        }]
    );
}

#[test]
fn stage2_keeps_a_trailing_eos_mark_that_was_in_the_input() {
    let mut generator = FakeGenerator::new(|line: &str| line.to_string());
    let output = run_stage2(&mut generator, "タグは </s>", SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "タグは </s>");
    assert!(!output.eos_stripped);
}

#[test]
fn generator_works_again_after_a_model_error() {
    let mut generator = FakeGenerator::new(|line: &str| line.replace("てすと", "テスト"));
    generator.fail_next = true;
    let failed = run_stage2(&mut generator, "てすと", SplitMode::Lines, &never_cancel());
    assert!(matches!(failed, Err(ProofreadError::Model(_))));
    let output = run_stage2(&mut generator, "てすと", SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "テスト");
}

#[test]
fn generator_works_again_after_a_cancellation() {
    let mut generator = FakeGenerator::new(|line: &str| line.replace("てすと", "テスト"));
    let cancelled = AtomicBool::new(true);
    let result = run_stage2(&mut generator, "てすと", SplitMode::Lines, &cancelled);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    let output = run_stage2(&mut generator, "てすと", SplitMode::Lines, &never_cancel()).expect("段階2");
    assert_eq!(output.text, "テスト");
}

#[test]
fn pipeline_lists_lines_left_as_the_stage1_output() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let mut generator = FakeGenerator::new(|line: &str| line.to_string());
    generator.overflow_inputs.push(FIXED.to_string());
    let text = format!("{SENTENCE}\n寒い");
    let result = proofread_with(&mut zenz, &analyzer, &mut generator, &text, &never_cancel()).expect("校閲");
    assert_eq!(result.final_text, format!("{FIXED}\n寒い"));
    assert_eq!(
        result.unproofread_lines(),
        &[SkippedLine {
            line: 1,
            reason: SkipReason::TooLong
        }]
    );
}

#[test]
fn stage2_stops_between_lines_and_inside_generation_when_cancelled() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut generator = FakeGenerator::new(|line: &str| line.to_string());
    generator.cancel_after = Some((1, &CANCEL));
    let result = run_stage2(&mut generator, "一\n二\n三", SplitMode::Lines, &CANCEL);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
    assert_eq!(generator.max_tokens_seen.len(), 1);

    let already = AtomicBool::new(true);
    let mut generator = FakeGenerator::new(|line: &str| line.to_string());
    let result = run_stage2(&mut generator, "一", SplitMode::Lines, &already);
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

#[test]
fn pipeline_runs_stage2_on_the_stage1_output_and_filters_large_edits() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let mut generator = FakeGenerator::new(|line: &str| line.replace("と寒い", "とても寒い"));
    let result = proofread_with(&mut zenz, &analyzer, &mut generator, SENTENCE, &never_cancel()).expect("校閲");
    assert_eq!(result.stage1.text, FIXED);
    assert_eq!(
        result.stage2.as_ref().map(|s| s.text.as_str()),
        Some("以外とても寒い。")
    );
    assert_eq!(result.outcome.as_ref().map(|o| o.status), Some(Stage2Status::Filtered));
    // 「ても」の挿入は 2 字なので残る
    assert_eq!(result.final_text, "以外とても寒い。");
    assert!(result.reverted().is_empty());
    assert!(result.timings.total_ms >= result.timings.stage1_ms);
}

#[test]
fn pipeline_falls_back_to_stage1_when_the_model_wraps_its_answer() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let mut generator = FakeGenerator::new(|line: &str| format!("修正した文章は次のとおりです：{line}"));
    let result = proofread_with(&mut zenz, &analyzer, &mut generator, SENTENCE, &never_cancel()).expect("校閲");
    assert_eq!(result.outcome.as_ref().map(|o| o.status), Some(Stage2Status::Wrapped));
    // Python の filtered の出力（採点に使う）は付け足しごとの文、アプリに見せる文は段階1 の出力
    assert!(result
        .outcome
        .as_ref()
        .is_some_and(|o| o.text.starts_with("修正した文章")));
    assert_eq!(result.final_text, FIXED);
}

#[test]
fn pipeline_reverts_an_edit_longer_than_two_characters() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = FakeZenz::default();
    let mut generator = FakeGenerator::new(|line: &str| line.replace("寒い", "暑苦しい"));
    let result = proofread_with(&mut zenz, &analyzer, &mut generator, SENTENCE, &never_cancel()).expect("校閲");
    assert_eq!(result.final_text, SENTENCE);
    assert_eq!(result.reverted().len(), 1);
}

#[test]
fn stage1_only_returns_the_stage1_output_without_stage2_or_filtering() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let text = format!("{SENTENCE}\n寒い");
    let result = proofread_stage1_only(&mut zenz, &analyzer, &text, &never_cancel()).expect("校閲");
    assert_eq!(result.final_text, format!("{FIXED}\n寒い"));
    assert_eq!(result.final_text, result.stage1.text);
    assert!(!result.stage2_ran() && result.stage2.is_none() && result.outcome.is_none());
    assert!(result.unproofread_lines().is_empty() && result.reverted().is_empty());
}

#[test]
fn stage1_only_can_be_cancelled() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let result = proofread_stage1_only(&mut zenz, &analyzer, SENTENCE, &AtomicBool::new(true));
    assert!(matches!(result, Err(ProofreadError::Cancelled)));
}

/// 関数ポインタで答える偽の生成器（型を書くとき用）
type PlainGenerator = FakeGenerator<fn(&str) -> String>;

/// `Proofreader::proofread` が使う分かれ道（段階2 のモデルがあるか）を、偽の部品で確かめる
#[test]
fn proofread_dispatches_on_whether_stage2_is_loaded() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let mut generator = FakeGenerator::new(|line: &str| line.replace("と寒い", "とても寒い"));
    let with_q = proofread(&mut zenz, &analyzer, Some(&mut generator), SENTENCE, &never_cancel()).expect("校閲");
    assert!(with_q.stage2_ran());
    assert_eq!(with_q.final_text, "以外とても寒い。");
    assert_eq!(generator.max_tokens_seen.len(), 1);

    let mut zenz = zenz_preferring_swap(4.0);
    let none: Option<&mut PlainGenerator> = None;
    let without_q = proofread(&mut zenz, &analyzer, none, SENTENCE, &never_cancel()).expect("校閲");
    assert!(!without_q.stage2_ran());
    assert_eq!(without_q.final_text, FIXED);
}

fn threshold(value: f64) -> Stage1Settings {
    Stage1Settings::new(value).expect("正しい閾値")
}

#[test]
fn a_lower_threshold_accepts_a_swap_that_the_default_rejects() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.5);
    let default = run_stage1(&mut zenz, &analyzer, SENTENCE, &never_cancel()).expect("段階1");
    assert_eq!(default.text, SENTENCE);
    assert_eq!(Stage1Settings::default().threshold(), 3.0);
    let output =
        run_stage1_with_settings(&mut zenz, &analyzer, SENTENCE, &threshold(2.0), &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
    assert_eq!(output.edits[0].margin, 2.5);
}

#[test]
fn a_margin_exactly_at_the_configured_threshold_is_accepted() {
    // 語単位の余裕は 4、文単位の余裕はちょうど 2.0（-10 + 2 と -10 の差。2 進数でも誤差なく 2.0）
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.0);
    let at = run_stage1_with_settings(&mut zenz, &analyzer, SENTENCE, &threshold(2.0), &never_cancel()).expect("段階1");
    assert_eq!(at.text, FIXED);
    assert_eq!(at.edits[0].margin, 2.0);
    let above =
        run_stage1_with_settings(&mut zenz, &analyzer, SENTENCE, &threshold(2.0001), &never_cancel()).expect("段階1");
    assert_eq!(above.text, SENTENCE);
}

#[test]
fn a_lower_threshold_still_searches_words_between_it_and_three() {
    // 元の表記の対数確率が -2.5 の語は、閾値 3 では探さないが、閾値 2 では探す
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.2);
    zenz.scores.insert("意外".to_string(), -2.5);
    zenz.beams
        .insert("イガイ".to_string(), vec![("以外".to_string(), -0.3)]);
    let output =
        run_stage1_with_settings(&mut zenz, &analyzer, SENTENCE, &threshold(2.0), &never_cancel()).expect("段階1");
    assert_eq!(output.text, FIXED);
}

#[test]
fn the_pipeline_passes_the_stage1_settings_through() {
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(2.5);
    let none: Option<&mut PlainGenerator> = None;
    let result =
        proofread_with_settings(&mut zenz, &analyzer, none, SENTENCE, &threshold(2.0), &never_cancel()).expect("校閲");
    assert_eq!(result.final_text, FIXED);
}

#[test]
fn changing_the_threshold_on_a_loaded_pipeline_takes_effect_on_the_next_call() {
    let none: Option<PlainGenerator> = None;
    let mut pipeline = Pipeline::new(
        zenz_preferring_swap(2.5),
        FakeAnalyzer::new(WORDS),
        none,
        Stage1Settings::default(),
    );
    assert_eq!(
        pipeline.proofread(SENTENCE, &never_cancel()).expect("校閲").final_text,
        SENTENCE
    );
    pipeline.set_stage1_settings(threshold(2.0));
    assert_eq!(pipeline.stage1_settings().threshold(), 2.0);
    assert_eq!(
        pipeline.proofread(SENTENCE, &never_cancel()).expect("校閲").final_text,
        FIXED
    );
    assert_eq!(pipeline.stage1(SENTENCE, &never_cancel()).expect("段階1").text, FIXED);
    pipeline.set_stage1_settings(Stage1Settings::default());
    assert_eq!(
        pipeline.proofread(SENTENCE, &never_cancel()).expect("校閲").final_text,
        SENTENCE
    );
}

#[test]
fn an_invalid_threshold_cannot_be_made() {
    for bad in [-1.0, -0.0001, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            matches!(Stage1Settings::new(bad), Err(SettingsError::InvalidThreshold(_))),
            "{bad}"
        );
    }
    assert_eq!(Stage1Settings::new(0.0).map(|s| s.threshold()), Ok(0.0));
}

#[test]
fn a_pipeline_with_a_generator_runs_stage2_with_the_new_threshold() {
    let generator: PlainGenerator = FakeGenerator::new(|line: &str| line.to_string());
    let mut pipeline = Pipeline::new(
        zenz_preferring_swap(2.5),
        FakeAnalyzer::new(WORDS),
        Some(generator),
        threshold(2.0),
    );
    assert!(pipeline.has_stage2());
    let result = pipeline.proofread(SENTENCE, &never_cancel()).expect("校閲");
    assert!(result.stage2_ran());
    assert_eq!(result.final_text, FIXED);
}

#[test]
fn stage1_skips_words_touching_a_stray_latin_run() {
    // 「意外」の直後に英字の跡（q）がある。同じ読みの別の漢字には変えない
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let text = "意外qと寒い。";
    let output = run_stage1(&mut zenz, &analyzer, text, &never_cancel()).expect("段階1");
    assert_eq!(output.text, text);
    assert!(output.candidates.iter().all(|c| c.original != "意外"));
    // 空白をはさめば、今までどおり直す
    let spaced = "意外 qと寒い。";
    zenz.scores.insert(spaced.to_string(), -10.0);
    zenz.scores.insert("以外 qと寒い。".to_string(), -6.0);
    let output = run_stage1(&mut zenz, &analyzer, spaced, &never_cancel()).expect("段階1");
    assert_eq!(output.text, "以外 qと寒い。");
}

#[test]
fn stage1_still_checks_words_glued_to_capitalized_latin() {
    // 大文字を含む英字（A など）は正しい書き方とみなし、くっついた語も今までどおり直す
    let analyzer = FakeAnalyzer::new(WORDS);
    let mut zenz = zenz_preferring_swap(4.0);
    let text = "意外Aと寒い。";
    zenz.scores.insert(text.to_string(), -10.0);
    zenz.scores.insert("以外Aと寒い。".to_string(), -6.0);
    let output = run_stage1(&mut zenz, &analyzer, text, &never_cancel()).expect("段階1");
    assert_eq!(output.text, "以外Aと寒い。");
}

#[test]
fn find_targets_skips_words_in_code_and_next_to_a_stray_run() {
    // 跡（q）に接する「意外」と、コードの中の「意外」は外れ、どちらにも当たらない「寒い」だけが残る
    let analyzer = FakeAnalyzer::new(WORDS);
    let text = "q意外と`k意外`と寒い";
    let morphemes = analyzer.tokenize(text).expect("解析");
    let targets: Vec<&str> = find_targets(text, &morphemes)
        .iter()
        .map(|m| m.surface.as_str())
        .collect();
    assert_eq!(targets, vec!["寒い"]);
}

#[test]
fn find_targets_skips_a_word_overlapping_a_stray_run() {
    // 形態素解析が跡ごと1語にまとめた場合（x意外）。英字を含むので漢字語ではなく、もともと対象外
    let analyzer = FakeAnalyzer::new(&[("x意外", "エックスイガイ"), ("寒い", "サムイ"), ("と", "ト")]);
    let text = "寒いx意外と寒い";
    let morphemes = analyzer.tokenize(text).expect("解析");
    let targets: Vec<(usize, usize)> = find_targets(text, &morphemes)
        .iter()
        .map(|m| (m.start, m.end))
        .collect();
    // 先頭の「寒い」は跡に接するので外れ、最後の「寒い」だけが残る
    assert_eq!(targets, vec![(6, 8)]);
}
