//! Menu-bar icon and its menu.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::app_state::AppState;
use crate::log;
use crate::notices;
use crate::onboarding;
use crate::session;
use crate::ui_windows;

const TRAY_ID: &str = "nogoji-tray";
const MENU_STATUS_ID: &str = "status";
const MENU_SETTINGS_ID: &str = "settings";
const MENU_FEEDBACK_ID: &str = "feedback";
/// The record item names the OS's file manager.
#[cfg(any(target_os = "macos", test))]
const MACOS_FEEDBACK_TEXT: &str = "記録を Finder で表示";
#[cfg(any(windows, test))]
const WINDOWS_FEEDBACK_TEXT: &str = "記録をエクスプローラーで表示";
#[cfg(target_os = "macos")]
const MENU_FEEDBACK_TEXT: &str = MACOS_FEEDBACK_TEXT;
#[cfg(windows)]
const MENU_FEEDBACK_TEXT: &str = WINDOWS_FEEDBACK_TEXT;
const MENU_DOWNLOAD_ID: &str = "download";
const MENU_DOWNLOAD_TEXT: &str = "モデルをダウンロード…";
/// Also used by the app menu's Cmd+Q item (`app_menu`).
pub const MENU_QUIT_ID: &str = "quit";
const MENU_SETTINGS_TEXT: &str = "設定…";
const MENU_QUIT_TEXT: &str = "終了";
const TOOLTIP: &str = "nogoji";
/// Shown until the model worker reports its first status.
const STATUS_INITIAL_TEXT: &str = crate::engine_state::LABEL_LOADING;

/// The disabled first item of the menu that shows the model status.
struct StatusItem(MenuItem<Wry>);

/// 「モデルをダウンロード…」 and its menu, while the files are missing.
struct DownloadItem(Mutex<Option<(Menu<Wry>, MenuItem<Wry>)>>);

/// Takes 「モデルをダウンロード…」 out of the menu (once the model worker
/// has started). Later calls do nothing. Safe from any thread.
pub fn remove_download_item(app: &AppHandle) {
    let Some(state) = app.try_state::<DownloadItem>() else {
        return;
    };
    let taken = state
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some((menu, item)) = taken {
        if let Err(error) = menu.remove(&item) {
            log::line(&format!("tray: download item not removed: {error}"));
        }
    }
}

/// Changes the status line in the menu. Safe from any thread.
pub fn set_status(app: &AppHandle, text: &str) {
    let Some(item) = app.try_state::<StatusItem>() else {
        log::line("tray: status item missing");
        return;
    };
    if let Err(error) = item.0.set_text(text) {
        log::line(&format!("tray: status update failed: {error}"));
    }
}
const EXIT_CODE_OK: i32 = 0;
/// Index of 「モデルをダウンロード…」: after the status line and the separator.
const DOWNLOAD_POSITION: usize = 2;
/// Template image (black + alpha); macOS tints it for light and dark menu bars.
const TRAY_ICON_PNG: &[u8] = include_bytes!("../icons/tray-template.png");

/// One clickable item of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActionItem {
    id: &'static str,
    text: &'static str,
}

/// The clickable items under the status line, in order.
/// 「記録を Finder で表示」 only with `feedback_enabled = true`.
fn action_items(with_feedback: bool) -> Vec<ActionItem> {
    let settings = ActionItem {
        id: MENU_SETTINGS_ID,
        text: MENU_SETTINGS_TEXT,
    };
    let feedback = ActionItem {
        id: MENU_FEEDBACK_ID,
        text: MENU_FEEDBACK_TEXT,
    };
    let quit = ActionItem {
        id: MENU_QUIT_ID,
        text: MENU_QUIT_TEXT,
    };
    if with_feedback {
        vec![settings, feedback, quit]
    } else {
        vec![settings, quit]
    }
}

/// `with_download`: add 「モデルをダウンロード…」 (files are missing).
/// `with_feedback`: add 「記録を Finder で表示」 (`feedback_enabled`).
pub fn create(app: &AppHandle, with_download: bool, with_feedback: bool) -> tauri::Result<()> {
    let status = MenuItem::with_id(
        app,
        MENU_STATUS_ID,
        STATUS_INITIAL_TEXT,
        false,
        None::<&str>,
    )?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&status, &separator])?;
    for item in action_items(with_feedback) {
        menu.append(&MenuItem::with_id(
            app,
            item.id,
            item.text,
            true,
            None::<&str>,
        )?)?;
    }
    if with_download {
        add_download_item(app, &menu)?;
    }
    app.manage(StatusItem(status));
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(TRAY_ICON_PNG)?)
        .icon_as_template(true)
        .tooltip(TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| on_menu_item(app, event.id().as_ref()))
        .build(app)?;
    Ok(())
}

/// Right under the separator, above 「設定…」; kept for [`remove_download_item`].
fn add_download_item(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let download = MenuItem::with_id(
        app,
        MENU_DOWNLOAD_ID,
        MENU_DOWNLOAD_TEXT,
        true,
        None::<&str>,
    )?;
    menu.insert(&download, DOWNLOAD_POSITION)?;
    app.manage(DownloadItem(Mutex::new(Some((menu.clone(), download)))));
    Ok(())
}

/// 「記録を Finder で表示」. The item exists only with `feedback_enabled`;
/// checked again here so a stray event cannot open the folder without it.
fn reveal_feedback(app: &AppHandle) {
    if !app.state::<AppState>().config().feedback_enabled {
        log::line("tray: feedback is disabled; not revealing the record");
        return;
    }
    notices::reveal_in_file_manager(app, &session::feedback_path(app));
}

fn on_menu_item(app: &AppHandle, id: &str) {
    match id {
        MENU_SETTINGS_ID => ui_windows::show_settings(app),
        MENU_DOWNLOAD_ID => onboarding::window::open(app),
        MENU_FEEDBACK_ID => reveal_feedback(app),
        MENU_QUIT_ID => {
            log::line("quit requested from the menu");
            app.exit(EXIT_CODE_OK);
        }
        other => log::line(&format!("unknown menu item '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(with_feedback: bool) -> Vec<&'static str> {
        action_items(with_feedback)
            .iter()
            .map(|item| item.text)
            .collect()
    }

    #[test]
    fn without_feedback_the_menu_has_no_record_item() {
        assert_eq!(texts(false), ["設定…", "終了"]);
    }

    #[test]
    fn with_feedback_the_record_item_sits_between_settings_and_quit() {
        assert_eq!(texts(true), ["設定…", MENU_FEEDBACK_TEXT, "終了"]);
        let ids: Vec<&str> = action_items(true).iter().map(|item| item.id).collect();
        assert_eq!(ids, [MENU_SETTINGS_ID, MENU_FEEDBACK_ID, MENU_QUIT_ID]);
    }

    #[test]
    fn the_record_item_names_each_os_file_manager() {
        assert_eq!(MACOS_FEEDBACK_TEXT, "記録を Finder で表示");
        assert_eq!(WINDOWS_FEEDBACK_TEXT, "記録をエクスプローラーで表示");
    }
}
