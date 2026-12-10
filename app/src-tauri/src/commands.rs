//! Commands the windows may call. Names mirror `COMMAND` in ipc.ts. Each
//! window's capability file (capabilities/*.json) lists the ones it may call.
//!
//! All of them return quickly: they only read state, hand a request to the
//! flow's thread, or (for the hotkey change) do a short registration. The
//! one exception is the first `settings_show_licenses`, which creates the
//! 「ライセンス」 window; it runs off the main thread (an async command).

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::app_state::AppState;
use crate::config;
use crate::engine::Engine;
use crate::hotkey::Hotkey;
use crate::licenses;
use crate::log;
use crate::login_item::{self, LoginItemSetting};
use crate::session::{self, Controller, Recording, View};
use crate::shortcut;
use crate::strength::Strength;
use crate::ui_windows;
use crate::user_words::edit::{EditError, WordList};
use crate::user_words::store;

const MESSAGE_FEEDBACK_DISABLED: &str = "この設定は使えません。";

/// Mirrors `HotkeySetting` in ipc.ts.
#[derive(Debug, Serialize)]
pub struct HotkeySetting {
    /// Form stored in config.toml, e.g. `Ctrl+Option+X`.
    hotkey: String,
    /// Form shown to the user, e.g. `⌃⌥X`.
    label: String,
}

impl From<Hotkey> for HotkeySetting {
    fn from(hotkey: Hotkey) -> Self {
        Self {
            hotkey: hotkey.canonical(),
            label: hotkey.label(),
        }
    }
}

#[tauri::command]
pub fn proofread_view(controller: State<'_, Controller>) -> View {
    controller.view()
}

#[tauri::command]
pub fn proofread_apply(app: AppHandle) {
    session::request_apply(&app);
}

#[tauri::command]
pub fn proofread_cancel(app: AppHandle) {
    session::request_cancel(&app);
}

/// 「手で修正する」: `gold` is the user's corrected text from the editor. It is
/// checked (length limit, a result must be showing) before it is used.
/// `record` is the 「この修正を記録する」 checkbox as shown at ⌘Enter; when
/// false, nothing is written to feedback.jsonl. With `feedback_enabled`
/// off in config.toml, nothing is written either way (session::record).
#[tauri::command]
pub fn proofread_record(app: AppHandle, gold: String, record: bool) -> Result<(), String> {
    session::request_record(&app, gold, Recording::from(record))
}

/// Mirrors `RecordSetting` in ipc.ts.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RecordSetting {
    /// `feedback_enabled` in config.toml: the editor shows the
    /// 「この修正を記録する」 checkbox only when true.
    enabled: bool,
    /// The checkbox as last left; always false when not `enabled`.
    checked: bool,
}

impl From<&config::Config> for RecordSetting {
    fn from(config: &config::Config) -> Self {
        Self {
            enabled: config.feedback_enabled,
            checked: config.feedback_enabled && config.record_edits,
        }
    }
}

/// Whether the editor offers recording, and the checkbox state config.toml holds.
#[tauri::command]
pub fn proofread_record_edits(state: State<'_, AppState>) -> RecordSetting {
    RecordSetting::from(&state.config())
}

/// `Err` (the message for the editor) while `feedback_enabled` is off.
fn check_feedback_enabled(config: &config::Config) -> Result<(), String> {
    if config.feedback_enabled {
        Ok(())
    } else {
        Err(MESSAGE_FEEDBACK_DISABLED.to_owned())
    }
}

/// Saved to config.toml first; returns the value now held. Refused (and
/// nothing written) when `feedback_enabled` is off: there is no checkbox.
#[tauri::command]
pub fn proofread_set_record_edits(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let state = app.state::<AppState>();
    check_feedback_enabled(&state.config())?;
    config::save_record_edits(&state.paths, enabled).map_err(|error| match error {
        // Already the whole message for the window.
        config::ConfigError::InvalidForSave => error.to_string(),
        other => format!("記録の設定を保存できませんでした。\n{other}"),
    })?;
    state.set_record_edits(enabled);
    log::line(&format!("record_edits set to {enabled}"));
    Ok(enabled)
}

/// Mirrors `Settings` in ipc.ts.
#[derive(Debug, Serialize)]
pub struct Settings {
    hotkey: HotkeySetting,
    /// `conservative` or `strong`.
    strength: &'static str,
    select_all_when_empty: bool,
    kana_style: bool,
    /// The models run on the CPU (no GPU found on Windows, or
    /// `gpu_enabled = false` in config.toml on any OS).
    cpu_only: bool,
    /// The reason is `gpu_enabled = false` (only with `cpu_only`).
    gpu_off_in_config: bool,
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>, engine: State<'_, Engine>) -> Settings {
    let config = state.config();
    // Read once: both fields come from the same load.
    let cpu = engine.cpu_only();
    Settings {
        hotkey: config.hotkey.into(),
        strength: config.strength.as_str(),
        select_all_when_empty: config.select_all_when_empty,
        kana_style: config.kana_style,
        cpu_only: cpu.runs_on_cpu(),
        gpu_off_in_config: cpu.gpu_off_in_config(),
    }
}

/// Saved to config.toml first; used from the next hotkey press.
#[tauri::command]
pub fn settings_set_select_all(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let state = app.state::<AppState>();
    config::save_select_all_when_empty(&state.paths, enabled)
        .map_err(|error| format!("設定を保存できませんでした。元の設定のままです。\n{error}"))?;
    state.set_select_all_when_empty(enabled);
    log::line(&format!("select_all_when_empty set to {enabled}"));
    Ok(enabled)
}

/// 「ひらがなで書くのがふつうの語を、ひらがなにする」. Saved to config.toml
/// first; the worker uses it from the next job (whatever the strength).
#[tauri::command]
pub fn settings_set_kana_style(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let state = app.state::<AppState>();
    config::save_kana_style(&state.paths, enabled)
        .map_err(|error| format!("設定を保存できませんでした。元の設定のままです。\n{error}"))?;
    state.set_kana_style(enabled);
    app.state::<Engine>().set_kana_style(enabled);
    Ok(enabled)
}

/// `strength` comes from the webview: only the two known names are used.
/// Saved to config.toml first; the worker uses it from the next job.
#[tauri::command]
pub fn settings_set_strength(app: AppHandle, strength: String) -> Result<&'static str, String> {
    let Some(strength) = Strength::parse(&strength) else {
        return Err(format!("修正の強さ \"{strength}\" は選べません。"));
    };
    let state = app.state::<AppState>();
    config::save_strength(&state.paths, strength)
        .map_err(|error| format!("設定を保存できませんでした。元の強さのままです。\n{error}"))?;
    state.set_strength(strength);
    app.state::<Engine>().set_strength(strength);
    Ok(strength.as_str())
}

/// `hotkey` comes from the webview: it is validated by `Hotkey::parse`
/// before anything is registered or written.
#[tauri::command]
pub fn settings_set_hotkey(app: AppHandle, hotkey: String) -> Result<HotkeySetting, String> {
    shortcut::change(&app, &hotkey)
        .map(HotkeySetting::from)
        .map_err(|error| error.to_string())
}

/// 「ログイン時に起動する」 as the OS reports it (not config.toml).
#[tauri::command]
pub fn settings_login_item(app: AppHandle) -> Result<LoginItemSetting, String> {
    login_item::os::read(&app)
}

/// Registers or removes the login item; returns the state the OS now reports.
#[tauri::command]
pub fn settings_set_login_item(app: AppHandle, enabled: bool) -> Result<bool, String> {
    login_item::os::set(&app, enabled)
}

/// 「英語のまま残す語」: the entries of words.txt as on disk now. Only a
/// failure is logged (the window lists again on every focus).
#[tauri::command]
pub fn settings_user_words(state: State<'_, AppState>) -> Result<WordList, EditError> {
    let listed = store::list(&state.paths.user_words_file);
    if listed.is_err() {
        log::line(&store::log_line("list", &listed));
    }
    listed
}

/// `word` comes from the webview: it is validated like a line of the file
/// before anything is written. The worker picks the change up before its
/// next proofread.
#[tauri::command]
pub fn settings_add_user_word(
    state: State<'_, AppState>,
    word: String,
) -> Result<WordList, EditError> {
    let added = store::add(&state.paths.user_words_file, &word);
    log::line(&store::log_line("add", &added));
    added
}

#[tauri::command]
pub fn settings_remove_user_word(
    state: State<'_, AppState>,
    word: String,
) -> Result<WordList, EditError> {
    let removed = store::remove(&state.paths.user_words_file, &word);
    log::line(&store::log_line("remove", &removed));
    removed
}

/// 「ライセンスの全文を開く」: shows nogoji's own read-only 「ライセンス」
/// window (and brings it to the front if it is already open).
///
/// `async`: run on Tauri's async runtime, not the main thread, because the
/// first call creates the window. Tauri's own docs ask for this when a
/// command builds a window (a sync command on Windows deadlocks), and it
/// keeps the event loop free while the build waits for it. The body stays
/// a plain function; its error still reaches the button.
#[tauri::command(async)]
pub fn settings_show_licenses(app: AppHandle) -> Result<(), String> {
    ui_windows::show_licenses(&app)
}

/// The 「ライセンス」 window's text, built into the binary (licenses.rs).
#[tauri::command]
pub fn licenses_text() -> &'static str {
    licenses::NOTICES_TEXT
}

/// Esc in the 「ライセンス」 window (the close button and Cmd+W go through
/// `ui_windows::on_window_event`).
#[tauri::command]
pub fn licenses_close(app: AppHandle) {
    ui_windows::hide_licenses(&app);
}

#[tauri::command]
pub fn settings_close(app: AppHandle) {
    ui_windows::hide_settings(&app);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::Config;
    use crate::paths::AppPaths;

    fn config(feedback_enabled: bool, record_edits: bool) -> Config {
        let paths = AppPaths::in_data_dir(Path::new("/tmp/n"), Path::new("/Users/u"));
        Config {
            feedback_enabled,
            record_edits,
            ..Config::defaults(&paths).expect("defaults")
        }
    }

    #[test]
    fn with_feedback_disabled_the_editor_gets_no_checkbox_and_no_recording() {
        assert_eq!(
            RecordSetting::from(&config(false, true)),
            RecordSetting {
                enabled: false,
                checked: false
            }
        );
    }

    #[test]
    fn saving_the_checkbox_is_refused_while_feedback_is_disabled() {
        for saved in [true, false] {
            assert_eq!(
                check_feedback_enabled(&config(false, saved)),
                Err("この設定は使えません。".to_owned())
            );
            assert_eq!(check_feedback_enabled(&config(true, saved)), Ok(()));
        }
    }

    #[test]
    fn with_feedback_enabled_the_checkbox_shows_the_saved_state() {
        for saved in [true, false] {
            assert_eq!(
                RecordSetting::from(&config(true, saved)),
                RecordSetting {
                    enabled: true,
                    checked: saved
                }
            );
        }
    }

    /// A command missing from build.rs or the window's capability fails only
    /// in the real app (no other test sees it).
    #[test]
    fn the_settings_window_may_call_the_kana_style_command() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/settings.json"))
                .expect("capabilities/settings.json");
        let granted = capability["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|permission| permission == "allow-settings-set-kana-style");
        assert!(granted);
        assert!(include_str!("../build.rs").contains("\"settings_set_kana_style\""));
        assert!(include_str!("lib.rs").contains("commands::settings_set_kana_style,"));
    }
}
