//! 「手で修正する」: append the user's correction to `feedback.jsonl` (only
//! with `feedback_enabled = true` in config.toml and while 「この修正を記録する」
//! is checked), then paste it through the usual paste flow (same clipboard
//! restore).
//!
//! The record holds text (that is its purpose); the app log gets only the
//! kind and the number of records. With recording off nothing about the
//! text is written anywhere.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

use super::review::apply_and_report;
use super::{close, show_message, show_notice, Recording};
use crate::app_state::AppState;
use crate::config::Config;
use crate::engine::{Engine, Proofread};
use crate::feedback::{
    self, FeedbackRecord, ModelInfo, ENGINE_DEMO, ENGINE_MODEL, FEEDBACK_FILE_NAME,
};
use crate::fsutil;
use crate::log;
use crate::platform::os::Target;
use crate::platform::ChangeCount;
use crate::textio::clipboard::Clipboard;
use crate::textio::guard::RestoreGuard;
use crate::textio::{Outcome, PasteAbort};

const MESSAGE_SAVE_FAILED: &str = "記録を保存できませんでした。";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// What was proofread, for the record.
pub(super) struct RecordContext<'a> {
    pub source: &'a str,
    pub proofread: &'a Proofread,
}

/// Where the records go: `feedback.jsonl` next to config.toml.
pub fn feedback_path(app: &AppHandle) -> PathBuf {
    app.state::<AppState>()
        .paths
        .data_dir
        .join(FEEDBACK_FILE_NAME)
}

/// Records (if `config.feedback_enabled`, `recording` is on and `gold`
/// differs from the output), then pastes `gold`.
/// `copied` is the clipboard guard of the flow and the changeCount after
/// the copy; `None` after 「修正なし」, whose guard was already restored:
/// then the clipboard is snapshotted again right here.
pub(super) fn record_and_paste(
    app: &AppHandle,
    config: &Config,
    target: &Target,
    context: &RecordContext<'_>,
    gold: &str,
    recording: Recording,
    copied: Option<(ChangeCount, RestoreGuard)>,
) -> Outcome {
    // The editor gives `\n`; record and paste with the copied text's breaks.
    let gold = feedback::match_newlines(gold, context.source);
    let saved = save_to(
        &feedback_path(app),
        config.feedback_enabled,
        recording,
        context,
        &gold,
        || model_info(app),
    );
    let (count, guard) = match copied {
        Some(copied) => copied,
        None => match fresh_guard(app) {
            Ok(fresh) => fresh,
            Err(abort) => {
                let outcome = close(app, target, Outcome::PasteAborted(abort));
                show_notice(app, abort);
                return outcome;
            }
        },
    };
    let outcome = apply_and_report(app, config, target, &gold, count, guard);
    if let Err(message) = saved {
        show_message(app, &message);
    }
    outcome
}

fn fresh_guard(app: &AppHandle) -> Result<(ChangeCount, RestoreGuard), PasteAbort> {
    let clipboard = Clipboard::new(app);
    match clipboard.snapshot() {
        Ok(snapshot) => Ok((
            snapshot.change_count(),
            RestoreGuard::new(clipboard, snapshot),
        )),
        Err(error) => {
            log::line(&format!("paste skipped: {error}"));
            Err(PasteAbort::clipboard_failed(error.is_busy()))
        }
    }
}

/// Appends the record to `path`. With `feedback_enabled` false (whatever
/// the page sent) or `Recording::Off`, touches nothing.
/// `Err` holds the Japanese message for the window.
fn save_to(
    path: &Path,
    feedback_enabled: bool,
    recording: Recording,
    context: &RecordContext<'_>,
    gold: &str,
    models: impl FnOnce() -> ModelInfo,
) -> Result<(), String> {
    if !feedback_enabled {
        log::line("feedback: disabled in config.toml, not recorded");
        return Ok(());
    }
    if recording == Recording::Off {
        log::line("feedback: recording turned off, not recorded");
        return Ok(());
    }
    let output = context.proofread.text.as_str();
    let Some(kind) = feedback::classify(context.source, output, gold) else {
        log::line("feedback: same as nogoji's output, not recorded");
        return Ok(());
    };
    let models = models();
    let record = FeedbackRecord {
        time: feedback::format_utc(now_millis()),
        kind,
        source: context.source,
        output,
        gold,
        stage1: &context.proofread.stage1,
        romaji: context.proofread.romaji.as_deref(),
        models: &models,
        strength: context.proofread.strength,
        app_version: APP_VERSION,
    };
    let line = feedback::to_line(&record).map_err(|error| {
        log::line(&format!(
            "feedback not saved: encode failed ({})",
            error.classify_name()
        ));
        MESSAGE_SAVE_FAILED.to_owned()
    })?;
    fsutil::append_line_private(path, line.as_bytes()).map_err(|error| {
        log::line(&format!("feedback not saved: {error}"));
        format!("{MESSAGE_SAVE_FAILED}{error}")
    })?;
    log::line(&format!("feedback recorded kind={}", kind.as_str()));
    Ok(())
}

fn model_info(app: &AppHandle) -> ModelInfo {
    if app.state::<Engine>().is_demo() {
        return ModelInfo {
            engine: ENGINE_DEMO,
            zenz_model: None,
            q_model: None,
            stage2_enabled: false,
            romaji_enabled: false,
            // The demo transform has no kana-style step.
            kana_style: false,
        };
    }
    let config = app.state::<AppState>().config();
    let models = config.models;
    ModelInfo {
        engine: ENGINE_MODEL,
        zenz_model: file_name(&models.zenz_model),
        q_model: models
            .stage2_enabled
            .then(|| file_name(&models.q_model))
            .flatten(),
        stage2_enabled: models.stage2_enabled,
        romaji_enabled: models.romaji_enabled,
        kana_style: config.kana_style,
    }
}

/// The file name only: the record does not need the user's folder layout.
fn file_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

/// The kind of a serde_json error, without its message (which may quote text).
trait ClassifyName {
    fn classify_name(&self) -> &'static str;
}

impl ClassifyName for serde_json::Error {
    fn classify_name(&self) -> &'static str {
        match self.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strength::Strength;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nogoji-record-test-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("clean old test dir");
        }
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn proofread() -> Proofread {
        Proofread {
            text: "明日はやすみでsう。".to_owned(),
            stage1: "明日はやすみでsう。".to_owned(),
            strength: Strength::Strong,
            romaji: None,
            unproofread: Vec::new(),
        }
    }

    fn models() -> ModelInfo {
        ModelInfo {
            engine: ENGINE_DEMO,
            zenz_model: None,
            q_model: None,
            stage2_enabled: false,
            romaji_enabled: false,
            kana_style: false,
        }
    }

    #[test]
    fn with_recording_off_nothing_is_written() {
        let dir = temp_dir("off");
        let path = dir.join(FEEDBACK_FILE_NAME);
        let proofread = proofread();
        let context = RecordContext {
            source: "明日はやすみでsう。",
            proofread: &proofread,
        };
        save_to(
            &path,
            true,
            Recording::Off,
            &context,
            "明日は休みです。",
            models,
        )
        .expect("ok");
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(&dir).expect("list").count(), 0);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn with_recording_on_one_line_is_appended() {
        let dir = temp_dir("on");
        let path = dir.join(FEEDBACK_FILE_NAME);
        let proofread = proofread();
        let context = RecordContext {
            source: "明日はやすみでsう。",
            proofread: &proofread,
        };
        save_to(
            &path,
            true,
            Recording::On,
            &context,
            "明日は休みです。",
            models,
        )
        .expect("ok");
        let text = std::fs::read_to_string(&path).expect("written");
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("明日は休みです。"), "{text}");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// `feedback_enabled = false` wins over a checked box (or a page that
    /// sends `record: true` anyway): nothing is written, not even the file.
    #[test]
    fn with_feedback_disabled_nothing_is_written_even_when_asked() {
        let dir = temp_dir("disabled");
        let path = dir.join(FEEDBACK_FILE_NAME);
        let proofread = proofread();
        let context = RecordContext {
            source: "明日はやすみでsう。",
            proofread: &proofread,
        };
        let mut asked_for_models = false;
        let saved = save_to(
            &path,
            false,
            Recording::On,
            &context,
            "明日は休みです。",
            || {
                asked_for_models = true;
                models()
            },
        );
        assert_eq!(saved, Ok(()));
        assert!(!asked_for_models);
        assert_eq!(std::fs::read_dir(&dir).expect("list").count(), 0);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
