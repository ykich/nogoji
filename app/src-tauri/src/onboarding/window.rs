//! The first-run window 「nogoji の準備」. Not in tauri.conf.json: it is
//! created on its first show (startup, the menu item or the hotkey) and only
//! hidden afterwards, like the 「ライセンス」 window.

use std::sync::{Mutex, PoisonError};

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::log;
use crate::ui_windows;

pub const LABEL: &str = "onboarding";
/// The page, in the built frontend (an input in vite.config.ts).
pub const PAGE: &str = "onboarding.html";
/// Same as the page's `<title>`.
pub const TITLE: &str = "nogoji の準備";
/// Logical points; the page scrolls if its text does not fit.
const WIDTH: f64 = 520.0;
const HEIGHT: f64 = 680.0;
const THREAD_NAME: &str = "nogoji-onboarding-window";

/// One get-or-create at a time, so two quick presses make one window.
static SHOWING: Mutex<()> = Mutex::new(());

/// Shows the window from a thread of its own: building a window waits for
/// the event loop, and the callers (setup, the tray menu, the hotkey) may be
/// on the main thread.
pub fn open(app: &AppHandle) {
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name(THREAD_NAME.to_owned())
        .spawn(move || show(&handle));
    if let Err(error) = spawned {
        log::line(&format!("window: onboarding not shown: {error}"));
    }
}

fn show(app: &AppHandle) {
    let _one_at_a_time = SHOWING.lock().unwrap_or_else(PoisonError::into_inner);
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => match build(app) {
            Ok(window) => {
                log::line("window: onboarding created");
                window
            }
            Err(error) => {
                log::line(&format!("window: create onboarding failed: {error}"));
                return;
            }
        },
    };
    if let Err(error) = window.show() {
        log::line(&format!("window: show onboarding failed: {error}"));
    }
    if let Err(error) = window.set_focus() {
        log::line(&format!("window: set_focus failed: {error}"));
    }
}

/// Fixed size, not maximizable (a hidden full-screen window would leave an
/// empty Space behind), like settings.
fn build(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    ui_windows::with_browser_args(WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App(PAGE.into()),
    ))
    .title(TITLE)
    .inner_size(WIDTH, HEIGHT)
    .center()
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .visible(false)
    .build()
}

/// 「あとで」, 「閉じる」, Esc, the close button and Cmd+W. Only hides; a
/// running download goes on.
pub fn hide(app: &AppHandle) {
    match app.get_webview_window(LABEL) {
        Some(window) => {
            if let Err(error) = window.hide() {
                log::line(&format!("window: hide onboarding failed: {error}"));
            }
        }
        None => log::line("window 'onboarding' is missing"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_SOURCE: &str = include_str!("../../../onboarding.html");

    #[test]
    fn the_window_is_not_made_at_startup() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("tauri.conf.json");
        let windows = conf["app"]["windows"].as_array().expect("windows list");
        assert!(windows.iter().all(|window| window["label"] != LABEL));
    }

    #[test]
    fn the_page_exists_and_is_built() {
        let vite = include_str!("../../../vite.config.ts");
        assert!(vite.contains(&format!("\"{PAGE}\"")));
        assert!(PAGE_SOURCE.contains(&format!("<title>{TITLE}</title>")));
    }

    /// The window may only use its own commands: no events, no plugin, no
    /// file or network access (the download runs in Rust).
    #[test]
    fn the_window_may_only_use_its_own_commands() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/onboarding.json"))
                .expect("capabilities/onboarding.json");
        assert_eq!(capability["windows"], serde_json::json!([LABEL]));
        assert_eq!(
            capability["permissions"],
            serde_json::json!([
                "allow-onboarding-status",
                "allow-onboarding-start",
                "allow-onboarding-progress",
                "allow-onboarding-cancel",
                "allow-onboarding-accessibility",
                "allow-onboarding-open-accessibility",
                "allow-onboarding-close"
            ])
        );
    }

    /// Every `src="…"` / `href="…"` value in `html`.
    fn sources(html: &str) -> Vec<&str> {
        ["src=\"", "href=\""]
            .iter()
            .flat_map(|attribute| html.split(attribute).skip(1))
            .filter_map(|rest| rest.split('"').next())
            .collect()
    }

    /// The page loads only nogoji's own files (no remote or protocol-relative
    /// source), and has no inline style (the release CSP blocks it).
    #[test]
    fn the_page_loads_only_its_own_files_and_has_no_inline_style() {
        let found = sources(PAGE_SOURCE);
        assert_eq!(found, ["/src/onboarding.ts", "/src/styles.css"]);
        for source in found {
            assert!(
                source.starts_with('/') && !source.starts_with("//"),
                "{source}"
            );
        }
        assert!(!PAGE_SOURCE.contains("style="));
        assert!(!PAGE_SOURCE.contains("<style"));
    }
}
