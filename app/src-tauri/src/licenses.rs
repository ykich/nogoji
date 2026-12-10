//! nogoji's own 「ライセンス」 window: its text and how it looks.
//! THIRD_PARTY_NOTICES.txt is written by tools/third_party_notices.py and
//! built into the binary, so the window never depends on a file on disk and
//! no other app opens (or could save over) the copy inside the signed .app.
//! The file is also in `bundle.resources` in tauri.conf.json, for anyone
//! looking in the bundle.
//!
//! The Windows build has its own list (other crates, the Vulkan and WebView2
//! SDK parts): THIRD_PARTY_NOTICES.windows.txt, written by the same tool and
//! shipped under the name THIRD_PARTY_NOTICES.txt (tauri.windows.conf.json).
//!
//! The window is not in tauri.conf.json: `ui_windows::show_licenses` creates it
//! on the first press of 「ライセンスの全文を開く」, so a start of the app
//! never pays for its webview.

/// The notices of this build's target, as they were when this binary was built.
#[cfg(not(windows))]
pub const NOTICES_TEXT: &str = include_str!("../THIRD_PARTY_NOTICES.txt");
// The Windows list is for the build with `--features vulkan` (its crates and
// the Vulkan SDK parts). The release script builds only that and refuses
// cuda; a dev build without the feature still shows this list.
#[cfg(windows)]
pub const NOTICES_TEXT: &str = include_str!("../THIRD_PARTY_NOTICES.windows.txt");

/// The page, in the built frontend (an input in vite.config.ts).
pub const WINDOW_PAGE: &str = "licenses.html";
/// Same as the page's `<title>`.
pub const WINDOW_TITLE: &str = "nogoji ライセンス";
/// Logical points.
pub const WINDOW_WIDTH: f64 = 640.0;
pub const WINDOW_HEIGHT: f64 = 720.0;
pub const WINDOW_MIN_WIDTH: f64 = 400.0;
pub const WINDOW_MIN_HEIGHT: f64 = 300.0;
// Checked when compiling: the window never opens smaller than its minimum.
const _: () = assert!(WINDOW_MIN_WIDTH <= WINDOW_WIDTH && WINDOW_MIN_HEIGHT <= WINDOW_HEIGHT);

#[cfg(test)]
mod tests {
    use super::*;

    /// The resource's name, as in `bundle.resources`.
    const NOTICES_FILE: &str = "THIRD_PARTY_NOTICES.txt";
    /// The first line tools/third_party_notices.py writes (TESTING.md 4.15).
    const FIRST_LINE: &str = "nogoji: third-party notices";
    /// The page's source, next to vite.config.ts.
    const PAGE_SOURCE: &str = include_str!("../../licenses.html");

    /// The target the list of this build names (in the Rust section's intro).
    #[cfg(not(windows))]
    const TARGET_TRIPLE: &str = "aarch64-apple-darwin";
    #[cfg(windows)]
    const TARGET_TRIPLE: &str = "x86_64-pc-windows-msvc";

    fn tauri_conf() -> serde_json::Value {
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json")
    }

    #[test]
    fn the_text_is_the_generated_notices() {
        assert_eq!(NOTICES_TEXT.lines().next(), Some(FIRST_LINE));
    }

    #[test]
    fn the_file_is_still_a_bundled_resource() {
        let conf = tauri_conf();
        let resources = conf["bundle"]["resources"]
            .as_array()
            .expect("resources list");
        assert!(resources.iter().any(|entry| entry == NOTICES_FILE));
    }

    #[test]
    fn the_windows_bundle_ships_its_own_list_under_the_same_name() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.windows.conf.json"))
                .expect("tauri.windows.conf.json");
        assert_eq!(
            conf["bundle"]["resources"]["THIRD_PARTY_NOTICES.windows.txt"],
            NOTICES_FILE
        );
    }

    #[test]
    fn the_text_is_the_list_of_this_target() {
        assert!(
            NOTICES_TEXT.contains(&format!("({TARGET_TRIPLE})")),
            "the notices do not name {TARGET_TRIPLE}"
        );
    }

    #[test]
    fn the_window_is_not_made_at_startup() {
        let conf = tauri_conf();
        let windows = conf["app"]["windows"].as_array().expect("windows list");
        assert!(windows
            .iter()
            .all(|window| window["label"] != crate::ui_windows::LICENSES_LABEL));
    }

    #[test]
    fn the_page_exists_and_is_built() {
        let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(WINDOW_PAGE);
        assert!(page.is_file(), "{} is missing", page.display());
        let vite = include_str!("../../vite.config.ts");
        assert!(vite.contains(&format!("\"{WINDOW_PAGE}\"")));
        assert!(PAGE_SOURCE.contains(&format!("<title>{WINDOW_TITLE}</title>")));
    }

    #[test]
    fn the_window_may_only_read_the_text_and_close_itself() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/licenses.json"))
                .expect("capabilities/licenses.json");
        assert_eq!(
            capability["windows"],
            serde_json::json!([crate::ui_windows::LICENSES_LABEL])
        );
        assert_eq!(
            capability["permissions"],
            serde_json::json!(["allow-licenses-text", "allow-licenses-close"])
        );
    }
}
