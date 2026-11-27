//! Keeps the webviews on nogoji's own pages. Pure decision plus the
//! plugin that applies it to every webview.

use tauri::plugin::TauriPlugin;
use tauri::{Manager, Url, Wry};

use crate::log;

const PLUGIN_NAME: &str = "nogoji-navigation";
/// Origin of the bundled frontend on macOS.
const APP_SCHEME: &str = "tauri";
const APP_HOST: &str = "localhost";
/// The same pages as served on other platforms; harmless to allow.
const APP_HTTP_HOST: &str = "tauri.localhost";
const HTTP_SCHEMES: [&str; 2] = ["http", "https"];

/// True when `url` is one of nogoji's own pages. `dev_url` is the Vite dev
/// server, allowed only in development builds.
pub fn is_allowed(url: &Url, dev_url: Option<&Url>) -> bool {
    let host = url.host_str();
    let bundled = url.scheme() == APP_SCHEME && host == Some(APP_HOST);
    let bundled_http = HTTP_SCHEMES.contains(&url.scheme()) && host == Some(APP_HTTP_HOST);
    let dev_server = dev_url.is_some_and(|dev| same_origin(url, dev));
    bundled || bundled_http || dev_server
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Blocks (and logs, without the path) any navigation away from the app.
pub fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new(PLUGIN_NAME)
        .on_navigation(|webview, url| {
            let config = webview.app_handle().config();
            let dev_url = config.build.dev_url.as_ref().filter(|_| tauri::is_dev());
            let allowed = is_allowed(url, dev_url);
            if !allowed {
                log::line(&format!(
                    "navigation blocked: scheme={} host={}",
                    url.scheme(),
                    url.host_str().unwrap_or("")
                ));
            }
            allowed
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("valid url")
    }

    #[test]
    fn bundled_pages_are_allowed() {
        assert!(is_allowed(&url("tauri://localhost/index.html"), None));
        assert!(is_allowed(&url("tauri://localhost/settings.html"), None));
        assert!(is_allowed(&url("tauri://localhost/licenses.html"), None));
        assert!(is_allowed(&url("tauri://localhost/onboarding.html"), None));
        assert!(is_allowed(&url("http://tauri.localhost/index.html"), None));
    }

    #[test]
    fn external_pages_are_blocked() {
        for text in [
            "https://example.com/",
            "http://localhost:1420/index.html",
            "tauri://example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
        ] {
            assert!(!is_allowed(&url(text), None), "{text}");
        }
    }

    #[test]
    fn the_dev_server_is_allowed_only_when_given() {
        let dev = url("http://localhost:1420");
        assert!(is_allowed(
            &url("http://localhost:1420/index.html"),
            Some(&dev)
        ));
        assert!(!is_allowed(
            &url("http://localhost:1421/index.html"),
            Some(&dev)
        ));
        assert!(!is_allowed(&url("https://localhost:1420/"), Some(&dev)));
        assert!(!is_allowed(&url("https://example.com/"), Some(&dev)));
    }
}
