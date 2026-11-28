//! Recording missed fixes and over-corrections, one JSON object per line.
//! Pure: classification, limits and the line itself. Writing the file is in
//! `session` (via `fsutil::append_line_private`).
//!
//! The record holds the user's text on purpose (it is the point of the
//! feature), so it goes only to `feedback.jsonl`, never to the app log.

use serde::Serialize;

use crate::strength::Strength;

/// Longest text (in characters) that is recorded; longer ones are refused.
pub const MAX_FEEDBACK_CHARS: usize = 20_000;
pub const FEEDBACK_FILE_NAME: &str = "feedback.jsonl";
/// Written as `engine` when the demo transform stood in for the models.
pub const ENGINE_MODEL: &str = "model";
pub const ENGINE_DEMO: &str = "demo";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackKind {
    /// nogoji left a mistake (source == output, gold differs).
    Missed,
    /// nogoji changed text that was right (source == gold, output differs).
    Overcorrected,
    /// Some of both, or a different fix.
    Mixed,
}

impl FeedbackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missed => "missed",
            Self::Overcorrected => "overcorrected",
            Self::Mixed => "mixed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackError {
    /// One of the texts is longer than [`MAX_FEEDBACK_CHARS`].
    TooLong { chars: usize, limit: usize },
    /// The corrected text is empty or only whitespace.
    Empty,
}

impl std::fmt::Display for FeedbackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong { chars, limit } => write!(
                f,
                "文章が長すぎるため置き換えられません（{chars} 字。{limit} 字まで）。"
            ),
            Self::Empty => write!(f, "空の文では置き換えられません。"),
        }
    }
}

/// `None` when the user's text equals nogoji's output: nothing to learn.
/// Line breaks are compared as `\n`: the style alone is not a correction.
pub fn classify(source: &str, output: &str, gold: &str) -> Option<FeedbackKind> {
    let (source, output, gold) = (to_lf(source), to_lf(output), to_lf(gold));
    if output == gold {
        None
    } else if source == gold {
        Some(FeedbackKind::Overcorrected)
    } else if source == output {
        Some(FeedbackKind::Missed)
    } else {
        Some(FeedbackKind::Mixed)
    }
}

/// Refuses texts over the limit; lengths are in characters.
pub fn check_lengths(
    source_chars: usize,
    output_chars: usize,
    gold_chars: usize,
) -> Result<(), FeedbackError> {
    let longest = source_chars.max(output_chars).max(gold_chars);
    if longest > MAX_FEEDBACK_CHARS {
        return Err(FeedbackError::TooLong {
            chars: longest,
            limit: MAX_FEEDBACK_CHARS,
        });
    }
    Ok(())
}

/// Refuses an empty or whitespace-only correction (nothing to record or paste).
pub fn check_gold(gold: &str) -> Result<(), FeedbackError> {
    if gold.trim().is_empty() {
        return Err(FeedbackError::Empty);
    }
    Ok(())
}

/// `gold` with the line breaks of `source`: the editor always gives `\n`,
/// but the copied text may use `\r\n` (or `\r`). Both the record and the
/// paste use the result, so an unchanged line stays byte-identical.
pub fn match_newlines(gold: &str, source: &str) -> String {
    let normalized = to_lf(gold);
    let style = if source.contains(CRLF) {
        CRLF
    } else if source.contains(CR) {
        CR
    } else {
        LF
    };
    if style == LF {
        normalized
    } else {
        normalized.replace(LF, style)
    }
}

const CRLF: &str = "\r\n";
const CR: &str = "\r";
const LF: &str = "\n";

/// Every line break (`\r\n`, `\r`, `\n`) as `\n`.
fn to_lf(text: &str) -> String {
    text.replace(CRLF, LF).replace(CR, LF)
}

/// Which models produced `output`. File names only, not full paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelInfo {
    pub engine: &'static str,
    pub zenz_model: Option<String>,
    pub q_model: Option<String>,
    pub stage2_enabled: bool,
    pub romaji_enabled: bool,
    /// 「ひらがなで書くのがふつうの語を、ひらがなにする」 (config.toml `kana_style`).
    pub kana_style: bool,
}

/// One record. Not `Debug`: it holds the user's text.
#[derive(Serialize)]
pub struct FeedbackRecord<'a> {
    pub time: String,
    pub kind: FeedbackKind,
    pub source: &'a str,
    pub output: &'a str,
    pub gold: &'a str,
    pub stage1: &'a str,
    /// The romaji stage's output; `None` (null) when it did not run.
    pub romaji: Option<&'a str>,
    #[serde(flatten)]
    pub models: &'a ModelInfo,
    /// 修正の強さ in effect when `output` was produced.
    pub strength: Strength,
    pub app_version: &'a str,
}

/// The record as one JSON line ending in `\n`. JSON escapes the newlines
/// inside the texts, so a record is always exactly one line.
pub fn to_line(record: &FeedbackRecord<'_>) -> Result<String, serde_json::Error> {
    let mut line = serde_json::to_string(record)?;
    line.push('\n');
    Ok(line)
}

/// `2026-11-23T10:00:00.123Z` from milliseconds since the Unix epoch.
pub fn format_utc(epoch_millis: u128) -> String {
    let days = epoch_millis / MILLIS_PER_DAY;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{}Z",
        crate::log::format_time_of_day(epoch_millis)
    )
}

const MILLIS_PER_DAY: u128 = 86_400_000;

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
/// Howard Hinnant's `civil_from_days`, for non-negative day counts.
fn civil_from_days(days: u128) -> (u128, u128, u128) {
    const DAYS_PER_ERA: u128 = 146_097;
    const EPOCH_SHIFT: u128 = 719_468; // 0000-03-01 to 1970-01-01
    let z = days + EPOCH_SHIFT;
    let era = z / DAYS_PER_ERA;
    let day_of_era = z - era * DAYS_PER_ERA;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153; // March = 0
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u128::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> ModelInfo {
        ModelInfo {
            engine: ENGINE_MODEL,
            zenz_model: Some("zenz.gguf".to_owned()),
            q_model: Some("q.gguf".to_owned()),
            stage2_enabled: true,
            romaji_enabled: true,
            kana_style: true,
        }
    }

    #[test]
    fn same_as_output_is_not_recorded() {
        assert_eq!(classify("いtも", "いつも", "いつも"), None);
        assert_eq!(classify("同じ", "同じ", "同じ"), None);
    }

    #[test]
    fn a_missed_fix_keeps_the_source() {
        assert_eq!(
            classify(
                "明日はやすみでsう。",
                "明日はやすみでsう。",
                "明日はやすみです。"
            ),
            Some(FeedbackKind::Missed)
        );
    }

    #[test]
    fn an_overcorrection_goes_back_to_the_source() {
        assert_eq!(
            classify(
                "ご確認おねがいします。",
                "ご確認のねがいします。",
                "ご確認おねがいします。"
            ),
            Some(FeedbackKind::Overcorrected)
        );
    }

    #[test]
    fn anything_else_is_mixed() {
        assert_eq!(
            classify("いtもこんにちわ", "いつもこんにちわ", "いつもこんにちは"),
            Some(FeedbackKind::Mixed)
        );
    }

    #[test]
    fn line_break_style_alone_does_not_change_the_kind() {
        // Copied with CRLF; the editor gives LF.
        assert_eq!(
            classify("一行目\r\n二行目", "一行目\r\n二行目", "一行目\n二行目"),
            None
        );
        assert_eq!(
            classify("いtも\r\nです", "いtも\r\nです", "いつも\nです"),
            Some(FeedbackKind::Missed)
        );
        assert_eq!(
            classify("正しい\r\n文", "正し\r\n文", "正しい\n文"),
            Some(FeedbackKind::Overcorrected)
        );
    }

    #[test]
    fn gold_takes_the_line_breaks_of_the_source() {
        assert_eq!(match_newlines("a\nb\n", "x\r\ny\r\n"), "a\r\nb\r\n");
        assert_eq!(match_newlines("a\nb", "x\ny"), "a\nb");
        assert_eq!(match_newlines("a\nb", "x\ry"), "a\rb");
        assert_eq!(match_newlines("a\r\nb", "one line"), "a\nb");
        assert_eq!(match_newlines("一行", "x\r\ny"), "一行");
    }

    #[test]
    fn an_empty_correction_is_refused() {
        assert_eq!(check_gold(""), Err(FeedbackError::Empty));
        assert_eq!(check_gold(" \n\t　"), Err(FeedbackError::Empty));
        assert_eq!(check_gold("文"), Ok(()));
        assert_eq!(
            FeedbackError::Empty.to_string(),
            "空の文では置き換えられません。"
        );
    }

    #[test]
    fn texts_up_to_the_limit_are_accepted() {
        assert_eq!(check_lengths(MAX_FEEDBACK_CHARS, 1, 1), Ok(()));
        assert_eq!(
            check_lengths(1, MAX_FEEDBACK_CHARS + 1, 1),
            Err(FeedbackError::TooLong {
                chars: MAX_FEEDBACK_CHARS + 1,
                limit: MAX_FEEDBACK_CHARS
            })
        );
        assert!(check_lengths(1, 1, MAX_FEEDBACK_CHARS + 5).is_err());
        let message = FeedbackError::TooLong {
            chars: 20_001,
            limit: 20_000,
        }
        .to_string();
        assert_eq!(
            message,
            "文章が長すぎるため置き換えられません（20001 字。20000 字まで）。"
        );
    }

    #[test]
    fn a_record_is_one_json_line_with_every_field() {
        let models = models();
        let record = FeedbackRecord {
            time: "2026-11-23T10:00:00.000Z".to_owned(),
            kind: FeedbackKind::Missed,
            source: "一行目\n二行目\"引用\"",
            output: "一行目\n二行目\"引用\"",
            gold: "一行目\n二行目「引用」",
            stage1: "一行目\n二行目\"引用\"",
            romaji: Some("一行目\n二行目\"引用\""),
            models: &models,
            strength: Strength::Strong,
            app_version: "0.1.0",
        };
        let line = to_line(&record).expect("serializes");
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1, "exactly one line");
        let value: serde_json::Value = serde_json::from_str(line.trim_end()).expect("valid JSON");
        assert_eq!(value["kind"], "missed");
        assert_eq!(value["gold"], "一行目\n二行目「引用」");
        assert_eq!(value["source"], "一行目\n二行目\"引用\"");
        assert_eq!(value["stage1"], "一行目\n二行目\"引用\"");
        assert_eq!(value["engine"], "model");
        assert_eq!(value["zenz_model"], "zenz.gguf");
        assert_eq!(value["q_model"], "q.gguf");
        assert_eq!(value["stage2_enabled"], true);
        assert_eq!(value["time"], "2026-11-23T10:00:00.000Z");
        assert_eq!(value["app_version"], "0.1.0");
        assert_eq!(value["strength"], "strong");
        assert_eq!(value["romaji"], "一行目\n二行目\"引用\"");
        assert_eq!(value["romaji_enabled"], true);
        assert_eq!(value["kana_style"], true);
    }

    #[test]
    fn a_record_says_when_the_kana_style_step_was_off() {
        let mut models = models();
        models.kana_style = false;
        let record = FeedbackRecord {
            time: "t".to_owned(),
            kind: FeedbackKind::Missed,
            source: "a",
            output: "a",
            gold: "b",
            stage1: "a",
            romaji: None,
            models: &models,
            strength: Strength::Strong,
            app_version: "0.1.0",
        };
        let line = to_line(&record).expect("serializes");
        let value: serde_json::Value = serde_json::from_str(line.trim_end()).expect("valid JSON");
        assert_eq!(value["kana_style"], false);
    }

    #[test]
    fn a_record_without_the_romaji_stage_has_romaji_null() {
        let mut models = models();
        models.romaji_enabled = false;
        let record = FeedbackRecord {
            time: "t".to_owned(),
            kind: FeedbackKind::Missed,
            source: "a",
            output: "a",
            gold: "b",
            stage1: "a",
            romaji: None,
            models: &models,
            strength: Strength::Conservative,
            app_version: "0.1.0",
        };
        let line = to_line(&record).expect("serializes");
        let value: serde_json::Value = serde_json::from_str(line.trim_end()).expect("valid JSON");
        assert!(value["romaji"].is_null());
        assert_eq!(value["romaji_enabled"], false);
    }

    #[test]
    fn utc_time_is_formatted_as_rfc3339() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00.000Z");
        // 2026-11-23T10:00:00.123Z
        assert_eq!(format_utc(1_795_428_000_123), "2026-11-23T10:00:00.123Z");
        // Leap day.
        assert_eq!(format_utc(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
