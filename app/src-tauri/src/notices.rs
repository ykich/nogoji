//! Native dialogs for problems the user must hear about. All non-blocking:
//! the callback form is used, so this is safe to call from any thread.

use std::path::Path;

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::config::ConfigError;
use crate::env;
use crate::log;
use crate::platform::os::shell;
use crate::platform::{RevealAs, ShellError};
use crate::ui_windows;

const TITLE: &str = "nogoji";
/// With this set to `1`, dialogs are written to the log instead of shown.
/// For automated launch checks, so no modal appears on someone's screen.
pub const NO_DIALOGS_ENV: &str = "NOGOJI_NO_DIALOGS";
const BUTTON_CLOSE: &str = "閉じる";
const BUTTON_OPEN_SETTINGS: &str = "設定を開く";
const BUTTON_OPEN_SYSTEM_SETTINGS: &str = "システム設定を開く";

/// True when dialogs (and windows that open by themselves) are turned off
/// by [`NO_DIALOGS_ENV`].
pub fn dialogs_off() -> bool {
    env::flag_set(NO_DIALOGS_ENV)
}

/// The line written instead of showing `kind`.
pub fn log_suppressed(kind: &str) {
    log::line(&format!("dialog suppressed ({NO_DIALOGS_ENV}): {kind}"));
}

/// True (and logged) when dialogs are turned off by [`NO_DIALOGS_ENV`].
/// The reason itself is logged by the caller already.
fn suppressed(kind: &str) -> bool {
    let off = dialogs_off();
    if off {
        log_suppressed(kind);
    }
    off
}

/// Text shared by the startup dialog and the settings window.
pub fn shortcut_unavailable_message(label: &str) -> String {
    format!(
        "ショートカット {label} を登録できませんでした。\n\
         ほかのアプリが同じショートカットを使っている可能性があります。"
    )
}

/// The hotkey could not be registered at startup: say so and offer settings.
pub fn shortcut_unavailable(app: &AppHandle, label: &str) {
    if suppressed("shortcut unavailable") {
        return;
    }
    let message = format!(
        "{}\n設定で別のショートカットを選んでください。",
        shortcut_unavailable_message(label)
    );
    let handle = app.clone();
    app.dialog()
        .message(message)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            BUTTON_OPEN_SETTINGS.to_owned(),
            BUTTON_CLOSE.to_owned(),
        ))
        .show(move |open_settings| {
            if open_settings {
                ui_windows::show_settings(&handle);
            }
        });
}

/// config.toml could not be used; the app runs on defaults.
pub fn config_problem(app: &AppHandle, config_file: &Path, problem: &ConfigError) {
    if suppressed("config problem") {
        return;
    }
    let message = format!(
        "設定ファイルを読み込めなかったため、既定の設定で動いています。\n\n\
         {problem}\n\n\
         ファイル: {}\n\
         修正してから nogoji を起動し直してください。",
        config_file.display()
    );
    app.dialog()
        .message(message)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCustom(BUTTON_CLOSE.to_owned()))
        .show(|_acknowledged| {});
}

/// The models could not be loaded; `message` lists the expected paths.
pub fn model_problem(app: &AppHandle, message: &str) {
    if suppressed("model problem") {
        return;
    }
    app.dialog()
        .message(message)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCustom(BUTTON_CLOSE.to_owned()))
        .show(|_acknowledged| {});
}

/// For people using the .app. A list entry left from a build signed with a
/// different certificate stays on but does not apply, hence the last line.
#[cfg(not(debug_assertions))]
const ACCESSIBILITY_MISSING_MESSAGE: &str = "アクセシビリティの許可がないため、文章を読み取れません。\n\n\
    システム設定 > プライバシーとセキュリティ > アクセシビリティ で nogoji をオンにしてください。\n\
    オンにしたあと、nogoji を起動し直してください。\n\n\
    一覧の nogoji がオンなのにこの案内が出るときは、nogoji を「-」で一覧から消し、「+」で「アプリケーション」フォルダの nogoji を足し直してください。";

/// Development builds run from a terminal, which holds the permission.
#[cfg(debug_assertions)]
const ACCESSIBILITY_MISSING_MESSAGE: &str =
    "アクセシビリティの許可がないため、文章を読み取れません。\n\n\
    システム設定 > プライバシーとセキュリティ > アクセシビリティ で nogoji をオンにしてください。\n\
    ターミナルから起動している場合は、nogoji ではなくそのターミナルアプリをオンにします。\n\
    オンにしたあと、nogoji (またはターミナルアプリ) を起動し直してください。";

/// Without the Accessibility permission Cmd+C / Cmd+V silently do nothing.
pub fn accessibility_missing(app: &AppHandle) {
    if suppressed("accessibility missing") {
        return;
    }
    app.dialog()
        .message(ACCESSIBILITY_MISSING_MESSAGE)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            BUTTON_OPEN_SYSTEM_SETTINGS.to_owned(),
            BUTTON_CLOSE.to_owned(),
        ))
        .show(|open| {
            if open {
                open_accessibility_pane();
            }
        });
}

/// Windows: `shell::reveal` refuses with PermissionDenied while nogoji runs
/// as administrator (an elevated Shell call would read the user's own
/// HKCU classes).
const REVEAL_ELEVATED_MESSAGE: &str =
    "nogoji が管理者として動いているため、エクスプローラーで開けません。\n\
    ふつうに起動し直してから、もう一度選んでください。";

/// Shows `path` selected in the file manager (Finder / Explorer), or its
/// folder if the file does not exist yet. Runs on its own thread: the menu
/// handler must not wait.
pub fn reveal_in_file_manager(app: &AppHandle, path: &Path) {
    let (how, target) = match path.parent() {
        Some(folder) if !path.exists() => (RevealAs::Folder, folder.to_path_buf()),
        _ => (RevealAs::Selected, path.to_path_buf()),
    };
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("nogoji-reveal".to_owned())
        .spawn(move || match shell::reveal(&target, how) {
            Ok(()) => {}
            Err(ShellError::Exit(status)) => log::line(&format!("reveal: exit {status}")),
            Err(ShellError::Failed(error)) => {
                log::line(&format!("reveal failed: {error}"));
                if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied {
                    reveal_elevated(&app);
                }
            }
        });
    if let Err(error) = spawned {
        log::line(&format!("reveal not started: {error}"));
    }
}

fn reveal_elevated(app: &AppHandle) {
    if suppressed("reveal elevated") {
        return;
    }
    app.dialog()
        .message(REVEAL_ELEVATED_MESSAGE)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCustom(BUTTON_CLOSE.to_owned()))
        .show(|_acknowledged| {});
}

/// Opens the OS settings where nogoji is allowed to send keys (macOS:
/// System Settings at Privacy & Security > Accessibility). Waits for the
/// OS to return: call it off the main thread. Windows has no such
/// permission (`os::input_permitted` is always true there) and its pages
/// never offer the button, so a call is only logged.
pub fn open_accessibility_pane() {
    if !cfg!(target_os = "macos") {
        log::line("open system settings: no input permission on this OS");
        return;
    }
    match shell::open_permission_settings() {
        Ok(()) => {}
        Err(ShellError::Exit(status)) => log::line(&format!("open system settings: exit {status}")),
        Err(ShellError::Failed(error)) => {
            log::line(&format!("open system settings failed: {error}"))
        }
    }
}
