//! 段階2 の絞り込みの振る舞い（例文はこのテスト用に作ったもの）。

use nogoji_core::{
    filter_edits, final_output, is_wrapped_output, normalize_output, Edit, FilterError, FilterOptions, Reading,
    ReadingError, RevertReason, Stage2Status, Strictness,
};

fn standard(max_edit_chars: usize) -> FilterOptions<'static> {
    FilterOptions {
        max_edit_chars,
        strictness: Strictness::Standard,
    }
}

fn reasons(text: &str, output: &str, options: &FilterOptions) -> Vec<(Edit, RevertReason)> {
    let result = filter_edits(text, output, options).expect("filter_edits");
    result
        .reverted
        .into_iter()
        .map(|reverted| (reverted.edit, reverted.reason))
        .collect()
}

#[test]
fn production_defaults_are_two_chars_and_not_strict() {
    let options = FilterOptions::default();
    assert_eq!(options.max_edit_chars, 2);
    assert!(matches!(options.strictness, Strictness::Standard));
}

#[test]
fn small_kana_fix_is_kept() {
    let result = filter_edits("あしたはやすみてす", "あしたはやすみです", &FilterOptions::default()).expect("filter");
    assert_eq!(result.text, "あしたはやすみです");
    assert_eq!(result.kept, vec![Edit::new(7, 8, "で")]);
    assert!(result.reverted.is_empty());
}

#[test]
fn kanji_to_kanji_edit_is_reverted() {
    let text = "社内の機械を逃した";
    let reverted = reasons(text, "社内の機会を逃した", &FilterOptions::default());
    assert_eq!(reverted, vec![(Edit::new(4, 5, "会"), RevertReason::Kanji)]);
}

#[test]
fn edit_longer_than_the_limit_is_reverted_and_limit_is_configurable() {
    let (text, output) = ("ぶんしょうをかく", "ぶんしょうをていねいにかく");
    assert_eq!(
        reasons(text, output, &standard(2)),
        vec![(Edit::new(6, 6, "ていねいに"), RevertReason::TooLarge)]
    );
    assert!(reasons(text, output, &standard(5)).is_empty());
}

#[test]
fn edits_inside_or_touching_protected_spans_are_reverted() {
    let text = "見て https://example.com/a です";
    // URL の中の置き換え
    let inside = reasons(text, "見て https://example.com/b です", &FilterOptions::default());
    assert_eq!(inside, vec![(Edit::new(23, 24, "b"), RevertReason::Protected)]);
    // URL の直後への挿入（URL の続きになってしまう）
    let touching = reasons(text, "見て https://example.com/ab です", &FilterOptions::default());
    assert_eq!(touching, vec![(Edit::new(24, 24, "b"), RevertReason::Protected)]);
}

#[test]
fn kept_and_reverted_edits_are_applied_independently() {
    let result = filter_edits("`ab` をつかいまs", "`ac` をつかいます", &FilterOptions::default()).expect("filter");
    assert_eq!(result.text, "`ab` をつかいます");
    assert_eq!(result.kept.len(), 1);
    assert_eq!(result.reverted.len(), 1);
}

#[test]
fn zero_limit_is_an_error() {
    assert_eq!(
        filter_edits("あ", "い", &standard(0)),
        Err(FilterError::InvalidMaxEditChars(0))
    );
}

#[test]
fn normalize_restores_outer_whitespace_and_keeps_empty_output_empty() {
    assert_eq!(normalize_output("  ねむい \n", "ねむい。"), "  ねむい。 \n");
    assert_eq!(normalize_output("ねむい", " \n"), "");
    assert_eq!(normalize_output("3 じにあう", "3じに あう"), "3 じにあう");
}

#[test]
fn wrapped_output_is_detected_at_the_edges() {
    assert!(is_wrapped_output("こんにちわ", "修正結果：こんにちは", 2));
    assert!(is_wrapped_output("こんにちわ", "こんにちは（修正しました）", 2));
    assert!(is_wrapped_output("きょうはてんきが", "きょうはてんきがいい。", 2));
    assert!(!is_wrapped_output("こんにちわ", "こんにちは。", 2));
    assert!(!is_wrapped_output("こんにちわ", "こんにちは", 2));
}

#[test]
fn final_output_reports_empty_and_wrapped_without_filtering() {
    let options = FilterOptions::default();
    let empty = final_output("ねむい", "  ", &options).expect("final_output");
    assert_eq!(
        (empty.status, empty.text.as_str(), empty.accepted_text()),
        (Stage2Status::Empty, "", None)
    );
    let wrapped = final_output("ねむい", "はい、修正しました。ねむい", &options).expect("final_output");
    assert_eq!(wrapped.status, Stage2Status::Wrapped);
    assert!(wrapped.is_wrapped() && wrapped.kept.is_empty() && wrapped.accepted_text().is_none());
    assert_eq!(wrapped.text, "はい、修正しました。ねむい");
}

#[test]
fn final_output_lists_edits_with_the_original_text() {
    let outcome = final_output("かいぎはあしたてす ", "かいぎはあしたです", &FilterOptions::default()).expect("final");
    assert_eq!(outcome.accepted_text(), Some("かいぎはあしたです "));
    let kept: Vec<_> = outcome
        .kept
        .iter()
        .map(|e| (e.start, e.end, e.before.as_str(), e.after.as_str()))
        .collect();
    assert_eq!(kept, vec![(7, 8, "て", "で")]);
}

/// 仮の読み: 決めた語だけを片仮名にする。
fn fake_reading(text: &str) -> Result<String, ReadingError> {
    if text.contains('×') {
        return Err(ReadingError::new("読めない目印"));
    }
    Ok(text
        .replace("出来", "デキ")
        .replace("でき", "デキ")
        .replace("日", "ヒ")
        .replace("火", "ヒ"))
}

fn strict(reading: &dyn Reading) -> FilterOptions<'_> {
    FilterOptions {
        max_edit_chars: 2,
        strictness: Strictness::Strict(reading),
    }
}

#[test]
fn strict_reverts_notation_only_changes_and_symbol_changes() {
    let same_reading = reasons("それは出来る", "それはできる", &strict(&fake_reading));
    assert_eq!(same_reading, vec![(Edit::new(3, 5, "でき"), RevertReason::SameReading)]);
    let symbol = reasons("そうだね", "そうだね。", &strict(&fake_reading));
    assert_eq!(symbol, vec![(Edit::new(4, 4, "。"), RevertReason::Symbol)]);
    // strict でなければ、どちらも残る
    assert!(reasons("それは出来る", "それはできる", &FilterOptions::default()).is_empty());
}

#[test]
fn strict_reverts_kanji_edits_when_the_reading_is_unavailable() {
    let reverted = reasons("×それは出来る", "×それはできる", &strict(&fake_reading));
    assert_eq!(reverted, vec![(Edit::new(4, 6, "でき"), RevertReason::ReadingError)]);
}

#[test]
fn strict_reverts_kanji_edits_that_only_jointly_keep_the_reading() {
    // 仮の読み = 漢字の数。1つずつ当てると数が変わる（1 → 0、1 → 2）が、2つ同時なら元と同じ 1 になる
    let kanji_count = |text: &str| -> Result<String, ReadingError> {
        Ok(text.chars().filter(|&ch| nogoji_core::is_kanji(ch)).count().to_string())
    };
    let result = filter_edits("山とかわ", "やまと川", &strict(&kanji_count)).expect("filter");
    assert_eq!(result.text, "山とかわ");
    assert!(result.kept.is_empty());
    let reverted: Vec<_> = result.reverted.into_iter().map(|r| (r.edit, r.reason)).collect();
    let expected = vec![
        (Edit::new(0, 1, "やま"), RevertReason::SameReading),
        (Edit::new(2, 4, "川"), RevertReason::SameReading),
    ];
    assert_eq!(reverted, expected);
}

/// アプリでは辞書を1回だけ開き、スレッドをまたいで共有する（`Arc<dyn Reading>`）。
#[test]
fn readings_can_be_shared_across_threads() {
    fn shareable<T: ?Sized + Send + Sync>() {}
    shareable::<dyn Reading>();
    let reading: std::sync::Arc<dyn Reading> = std::sync::Arc::new(fake_reading);
    let worker = std::thread::spawn(move || reading.reading("あ").is_ok());
    assert!(worker.join().expect("スレッドが終わる"));
}

#[test]
fn reading_error_keeps_the_underlying_error_as_its_source() {
    use std::error::Error;
    let cause = std::io::Error::new(std::io::ErrorKind::NotFound, "辞書がない");
    let error = ReadingError::with_source("辞書を開けない", cause);
    let source = error.source().expect("元のエラーを持つ");
    assert!(source.to_string().contains("辞書がない"));
    assert!(ReadingError::new("目印").source().is_none());
    assert_eq!(error.clone(), error);
}
