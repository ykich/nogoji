//! The app menu (shown only while a nogoji window is key, since nogoji has
//! no Dock icon). Replaces Tauri's default macOS menu for one reason: its
//! 「終了」 item sends `terminate:`, which ends the process without an
//! `ExitRequested` event, so a running flow could not restore the
//! clipboard. Here Cmd+Q is an ordinary item with the tray's quit id, handled
//! by the tray's menu handler (Tauri delivers every menu event there).

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Wry};

use crate::tray::MENU_QUIT_ID;

const APP_SUBMENU_TEXT: &str = "nogoji";
const EDIT_SUBMENU_TEXT: &str = "編集";
const WINDOW_SUBMENU_TEXT: &str = "ウインドウ";
const QUIT_TEXT: &str = "nogoji を終了";
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";

pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let quit = MenuItem::with_id(app, MENU_QUIT_ID, QUIT_TEXT, true, Some(QUIT_ACCELERATOR))?;
    let app_menu = Submenu::with_items(app, APP_SUBMENU_TEXT, true, &[&quit])?;
    // Keeps Cmd+C / Cmd+A working inside the windows (e.g. copying from the
    // result pane), as the default menu did.
    let edit_menu = Submenu::with_items(
        app,
        EDIT_SUBMENU_TEXT,
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    // Cmd+W asks the window to close, which `ui_windows::on_window_event` turns
    // into cancel (proofread) or hide (settings, licenses).
    let window_menu = Submenu::with_items(
        app,
        WINDOW_SUBMENU_TEXT,
        true,
        &[&PredefinedMenuItem::close_window(app, None)?],
    )?;
    Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu])
}
