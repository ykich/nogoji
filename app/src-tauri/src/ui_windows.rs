//! The windows: show, hide, and the proofread window's size. The first-run
//! window lives in `onboarding::window`.
//! Window methods may be called from any thread; Tauri hops to the main
//! thread itself. Proofread and settings come from tauri.conf.json, built
//! in setup by [`create_at_startup`]; licenses is created on its first show.

use tauri::utils::config::WindowConfig;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent,
};

use crate::app_state::AppState;
use crate::licenses;
use crate::log;
use crate::onboarding;
use crate::platform::os::place_window;
use crate::platform::PlaceError;
use crate::session;
use crate::window_size::{self, WindowSize};

pub const PROOFREAD_LABEL: &str = "proofread";
pub const SETTINGS_LABEL: &str = "settings";
pub const LICENSES_LABEL: &str = "licenses";
/// Tells the settings page to reload its values. Mirrors `EVENT` in ipc.ts.
const EVENT_SETTINGS_OPENED: &str = "settings:opened";
/// `set_focus` is tried this many times before the flow is cancelled.
const FOCUS_ATTEMPTS: u32 = 2;

fn window(app: &AppHandle, label: &str) -> Option<WebviewWindow> {
    let window = app.get_webview_window(label);
    if window.is_none() {
        log::line(&format!("window '{label}' is missing"));
    }
    window
}

fn log_failure(action: &str, result: tauri::Result<()>) {
    if let Err(error) = result {
        log::line(&format!("window: {action} failed: {error}"));
    }
}

/// Logical size of the screen the window is on (or the primary screen).
fn screen_size(window: &WebviewWindow) -> Option<WindowSize> {
    let monitor = match window.current_monitor() {
        Ok(Some(monitor)) => Some(monitor),
        _ => window.primary_monitor().ok().flatten(),
    }?;
    let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
    Some(WindowSize {
        width: size.width,
        height: size.height,
    })
}

/// Builds the windows in tauri.conf.json, then sizes proofread. Call it in
/// setup after every `manage`: a page calls commands as it loads (e.g.
/// `proofread_record_edits`), and those read the managed state. Tauri
/// itself would build them before setup runs, so they are all
/// `"create": false`.
pub fn create_at_startup(app: &AppHandle) -> tauri::Result<()> {
    for config in deferred(&app.config().app.windows) {
        // A setup error ends in Tauri's panic, which keeps no message:
        // log which window failed and why first.
        WebviewWindowBuilder::from_config(app, config)
            .and_then(|builder| with_browser_args(builder).build())
            .map_err(|error| {
                log::line(&format!("window '{}' not built: {error}", config.label));
                error
            })?;
    }
    prepare_proofread(app);
    Ok(())
}

/// Every window is built through this, so all of them start WebView2 with
/// the same arguments (Windows: see `platform::WEBVIEW_BROWSER_ARGS`; they
/// must match, or the second window is refused). Elsewhere the builder is
/// returned as it is.
pub fn with_browser_args<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    #[cfg(windows)]
    let builder = builder.additional_browser_args(crate::platform::WEBVIEW_BROWSER_ARGS);
    builder
}

/// The configured windows Tauri did not build itself.
fn deferred(windows: &[WindowConfig]) -> impl Iterator<Item = &WindowConfig> {
    windows.iter().filter(|config| !config.create)
}

/// Sizes the hidden proofread window at startup: the remembered size, or
/// 70% of the screen width the first time.
fn prepare_proofread(app: &AppHandle) {
    let Some(window) = window(app, PROOFREAD_LABEL) else {
        return;
    };
    let state = app.state::<AppState>();
    let stored = match window_size::load(&state.paths.window_state_file) {
        Ok(stored) => stored,
        Err(error) => {
            log::line(&format!("window size: {error}; using the default"));
            None
        }
    };
    let Some(screen) = screen_size(&window) else {
        log::line("window size: screen unknown; keeping the configured size");
        return;
    };
    let size = window_size::initial_size(stored, screen);
    if let Some(stored) = stored {
        state.set_saved_window_size(stored);
    }
    log::line(&format!(
        "window size: {}x{} (stored={}, screen={}x{})",
        size.width,
        size.height,
        stored.is_some(),
        screen.width,
        screen.height
    ));
    log_failure(
        "set_size",
        window.set_size(LogicalSize::new(size.width, size.height)),
    );
    log_failure("center", window.center());
}

/// Shows the window and gives it the keyboard. Without focus Enter / Esc
/// cannot reach it, so the flow is cancelled (as if Esc had been pressed)
/// rather than left on screen unanswerable.
pub fn show_proofread(app: &AppHandle) {
    let Some(window) = window(app, PROOFREAD_LABEL) else {
        session::request_cancel(app);
        return;
    };
    place_on_active_screen(app, &window);
    log_failure("show", window.show());
    if !focus_with_retry(&window) {
        log::line("window: no focus; cancelling the flow");
        session::request_cancel(app);
    }
}

pub fn focus_proofread(app: &AppHandle) {
    if let Some(window) = window(app, PROOFREAD_LABEL) {
        focus_with_retry(&window);
    }
}

/// `set_focus` also activates nogoji, so Enter / Esc reach the window.
fn focus_with_retry(window: &WebviewWindow) -> bool {
    for attempt in 1..=FOCUS_ATTEMPTS {
        match window.set_focus() {
            Ok(()) => return true,
            Err(error) => log::line(&format!(
                "window: set_focus attempt {attempt} failed: {error}"
            )),
        }
    }
    false
}

/// Shows the proofread window above other apps without taking focus, for a
/// short notice. Undone by [`hide_notice`].
pub fn show_notice(app: &AppHandle) {
    if let Some(window) = window(app, PROOFREAD_LABEL) {
        log_failure("set_always_on_top", window.set_always_on_top(true));
        place_on_active_screen(app, &window);
        log_failure("show", window.show());
    }
}

pub fn hide_notice(app: &AppHandle) {
    hide_proofread(app);
}

/// Every way the window goes away (Enter, Esc, notice, panic cleanup) ends
/// here, so always-on-top from a notice can never outlive it.
pub fn hide_proofread(app: &AppHandle) {
    if let Some(window) = window(app, PROOFREAD_LABEL) {
        remember_size(app, &window);
        log_failure("hide", window.hide());
        log_failure("set_always_on_top", window.set_always_on_top(false));
    }
}

/// Puts the proofread window on the display under the mouse pointer,
/// centred, with the remembered size (shrunk if the display is smaller).
/// Falls back to the OS's main screen (macOS: the one with the focused
/// window), then to the primary display. Done before every show: the size
/// is kept, the position follows the user.
fn place_on_active_screen(app: &AppHandle, window: &WebviewWindow) {
    let stored = app.state::<AppState>().saved_window_size();
    match place_window(app, window, stored) {
        Ok(Some(index)) => log::line(&format!("window: placed on display {index}")),
        Ok(None) => log::line("window: no display found; left where it was"),
        Err(PlaceError::NoNativeWindow(error)) => {
            log::line(&format!("window: no native window to place: {error}"));
        }
        Err(PlaceError::Call(error)) => log::line(&format!("window: placing failed: {error}")),
    }
}

/// Saves the window's size if the user changed it.
fn remember_size(app: &AppHandle, window: &WebviewWindow) {
    let (Ok(physical), Ok(scale)) = (window.inner_size(), window.scale_factor()) else {
        log::line("window size: could not read the current size");
        return;
    };
    let logical = physical.to_logical::<f64>(scale);
    let current = WindowSize {
        width: logical.width,
        height: logical.height,
    };
    let state = app.state::<AppState>();
    let changed = state
        .saved_window_size()
        .is_none_or(|saved| saved.differs_from(&current));
    if !changed {
        return;
    }
    match window_size::save(&state.paths.window_state_file, current) {
        Ok(()) => {
            state.set_saved_window_size(current);
            log::line(&format!(
                "window size: saved {}x{}",
                current.width, current.height
            ));
        }
        Err(error) => log::line(&format!("window size: {error}")),
    }
}

pub fn show_settings(app: &AppHandle) {
    if let Some(window) = window(app, SETTINGS_LABEL) {
        if let Err(error) = app.emit_to(SETTINGS_LABEL, EVENT_SETTINGS_OPENED, ()) {
            log::line(&format!("window: settings event failed: {error}"));
        }
        log_failure("show", window.show());
        log_failure("set_focus", window.set_focus());
    }
}

pub fn hide_settings(app: &AppHandle) {
    if let Some(window) = window(app, SETTINGS_LABEL) {
        log_failure("hide", window.hide());
    }
}

/// 「ライセンスの全文を開く」 in the settings window. The first press creates
/// the window (it is not in tauri.conf.json); later presses show the same
/// one. The page loads its text itself. A failed create or `show` is
/// returned for the button; a failed `set_focus` is only logged (the window
/// is on screen anyway).
///
/// Call it off the main thread (`settings_show_licenses` is an async
/// command): building a window waits for the event loop.
pub fn show_licenses(app: &AppHandle) -> Result<(), String> {
    // Not `window()`: no window yet is the normal first press, not a problem.
    let window = match app.get_webview_window(LICENSES_LABEL) {
        Some(window) => window,
        None => {
            let built = build_licenses(app).map_err(|error| {
                log::line(&format!("window: create licenses failed: {error}"));
                error.to_string()
            })?;
            // TESTING.md 4.15 checks for this line (once per run).
            log::line("window: licenses created");
            built
        }
    };
    window.show().map_err(|error| {
        log::line(&format!("window: show licenses failed: {error}"));
        error.to_string()
    })?;
    log_failure("set_focus", window.set_focus());
    Ok(())
}

/// Created hidden, then shown by [`show_licenses`]. Not maximizable, like
/// settings: the green button would otherwise go full screen, and hiding a
/// full-screen window leaves an empty Space behind.
fn build_licenses(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let page = WebviewUrl::App(licenses::WINDOW_PAGE.into());
    with_browser_args(WebviewWindowBuilder::new(app, LICENSES_LABEL, page))
        .title(licenses::WINDOW_TITLE)
        .inner_size(licenses::WINDOW_WIDTH, licenses::WINDOW_HEIGHT)
        .min_inner_size(licenses::WINDOW_MIN_WIDTH, licenses::WINDOW_MIN_HEIGHT)
        .center()
        .resizable(true)
        .minimizable(false)
        .maximizable(false)
        .visible(false)
        .build()
}

/// Esc, the close button and Cmd+W. Only hides: the next press of the
/// button shows the same window, with its text already loaded.
pub fn hide_licenses(app: &AppHandle) {
    if let Some(window) = window(app, LICENSES_LABEL) {
        log_failure("hide", window.hide());
    }
}

/// Closing a window only hides it; once made, a window lives as long as the
/// app.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    api.prevent_close();
    let app = window.app_handle();
    match window.label() {
        // The close button means the same as Esc.
        PROOFREAD_LABEL => session::request_cancel(app),
        SETTINGS_LABEL => hide_settings(app),
        LICENSES_LABEL => hide_licenses(app),
        // A running download goes on; the menu item shows it again.
        onboarding::window::LABEL => onboarding::window::hide(app),
        other => log::line(&format!("close requested for unknown window '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every window must go through `with_browser_args`: on Windows a
    /// window built without the arguments is refused by WebView2 (or
    /// starts the browser without them). Each source file that builds a
    /// window calls the helper as often as it builds one.
    #[test]
    fn every_window_builder_uses_the_browser_args_helper() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read src") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        // Built here so this test's own text does not count.
        let builds = [
            format!("{}::new(", "WebviewWindowBuilder"),
            format!("{}::from_config(", "WebviewWindowBuilder"),
            format!("{}::new(", "WebviewBuilder"),
        ];
        let helper = format!("{}(", "with_browser_args");
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut total = 0;
        for file in files {
            let text = std::fs::read_to_string(&file).expect("read source");
            let built: usize = builds
                .iter()
                .map(|b| text.matches(b.as_str()).count())
                .sum();
            let wrapped = text.matches(helper.as_str()).count();
            assert_eq!(built, wrapped, "{}", file.display());
            total += built;
        }
        // proofread and settings (from_config), licenses, onboarding.
        assert_eq!(total, 3);
    }

    fn configured_windows() -> Vec<serde_json::Value> {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        conf["app"]["windows"]
            .as_array()
            .expect("windows list")
            .clone()
    }

    /// Tauri makes a `"create": true` window before setup runs, so its page
    /// could call a command before `AppState` is managed. Every window
    /// must say `false`; `create_at_startup` builds them after.
    #[test]
    fn every_configured_window_waits_for_setup() {
        let windows = configured_windows();
        for window in &windows {
            assert_eq!(window["create"], false, "{window}");
        }
        let labels: Vec<&str> = windows
            .iter()
            .map(|window| window["label"].as_str().expect("label"))
            .collect();
        assert_eq!(labels, [PROOFREAD_LABEL, SETTINGS_LABEL]);
    }

    /// A window Tauri made already is not built a second time.
    #[test]
    fn only_the_windows_tauri_left_are_built() {
        let window = |label: &str, create: bool| WindowConfig {
            label: label.to_owned(),
            create,
            ..WindowConfig::default()
        };
        let windows = [window("made", true), window("left", false)];
        let labels: Vec<&str> = deferred(&windows)
            .map(|config| config.label.as_str())
            .collect();
        assert_eq!(labels, ["left"]);
    }
}
