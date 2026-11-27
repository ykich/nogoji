//! Registers the global hotkey and changes it from the settings window.

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::app_state::AppState;
use crate::config::{self, ConfigError};
use crate::hotkey::{Hotkey, HotkeyError};
use crate::log;
use crate::notices;
use crate::session;

#[derive(Debug)]
pub enum ChangeError {
    Invalid(HotkeyError),
    /// The OS refused the registration; the previous hotkey is still active.
    Unavailable {
        label: String,
    },
    /// Registered fine but config.toml could not be written; rolled back.
    Save(ConfigError),
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "{reason}"),
            Self::Unavailable { label } => write!(
                f,
                "{}\n元のショートカットのままにしました。",
                notices::shortcut_unavailable_message(label)
            ),
            Self::Save(error) => write!(
                f,
                "設定を保存できませんでした。元のショートカットのままにしました。\n{error}"
            ),
        }
    }
}

/// The plugin, with every press of a registered shortcut starting a flow.
/// The handler only hands off to `session`; it never blocks.
pub fn plugin() -> TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                session::on_hotkey(app);
            }
        })
        .build()
}

/// Registers the configured hotkey. On failure the user is told (dialog with
/// a button to open settings) and the app keeps running without a hotkey.
pub fn register_at_startup(app: &AppHandle) {
    let state = app.state::<AppState>();
    let hotkey = state.config().hotkey;
    match app.global_shortcut().register(hotkey.shortcut) {
        Ok(()) => {
            state.set_registered_hotkey(Some(hotkey));
            log::line(&format!("hotkey registered: {}", hotkey.canonical()));
        }
        Err(error) => {
            log::line(&format!(
                "hotkey NOT registered: {} ({error})",
                hotkey.canonical()
            ));
            notices::shortcut_unavailable(app, &hotkey.label());
        }
    }
}

/// Switches to a new hotkey: validate, register, save, then drop the old
/// one. The old hotkey stays registered until the new one is fully in place,
/// so any failure leaves the previous state.
pub fn change(app: &AppHandle, text: &str) -> Result<Hotkey, ChangeError> {
    let new = Hotkey::parse(text).map_err(ChangeError::Invalid)?;
    let state = app.state::<AppState>();
    let old = state.registered_hotkey();
    if old == Some(new) {
        return Ok(new);
    }
    let shortcuts = app.global_shortcut();
    shortcuts.register(new.shortcut).map_err(|error| {
        log::line(&format!(
            "hotkey change refused: {} ({error})",
            new.canonical()
        ));
        ChangeError::Unavailable { label: new.label() }
    })?;
    if let Err(error) = config::save_hotkey(&state.paths, &new) {
        if let Err(rollback) = shortcuts.unregister(new.shortcut) {
            log::line(&format!("hotkey rollback failed: {rollback}"));
        }
        return Err(ChangeError::Save(error));
    }
    if let Some(old) = old {
        if let Err(error) = shortcuts.unregister(old.shortcut) {
            // The new hotkey works; the old one merely stays active as well
            // until the next launch.
            log::line(&format!(
                "old hotkey {} could not be unregistered: {error}",
                old.canonical()
            ));
        }
    }
    state.set_active_hotkey(new);
    log::line(&format!("hotkey changed: {}", new.canonical()));
    Ok(new)
}
