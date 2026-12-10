//! The browser arguments every WebView2 window starts with.
//!
//! WebView2 is Chromium: left alone it talks to Microsoft from inside
//! nogoji's own process tree. Measured on 2026-12-10 with WebView2 Runtime
//! 158.0.4370.61, tauri 2.12.7 and wry 0.57.3: a release build, 15 minutes
//! from a fresh and from a used user data folder, read from WebView2's
//! NetLog (`--log-net-log`) and from the TCP and UDP sockets of nogoji's
//! process tree every 5 s. Without these arguments it fetched its
//! configuration (config.edge.skype.com) on a fresh folder, posted to the
//! component updater (edge.microsoft.com) from 60 s on, and looked up
//! `wpad` for proxy discovery. With them: no name resolved outside
//! localhost, no connection off the machine, and every window still
//! works. Re-measure after a tauri/wry or WebView2 change.
//!
//! Not controlled from here: the WebView2 Runtime is updated by Microsoft
//! Edge Update, a separate Windows service; diagnostic data follows the
//! Windows diagnostic data setting; crash dumps are written by WebView2's
//! crashpad handler, which these switches do not turn off.
//!
//! wry passes these instead of its own defaults (it does not add to
//! them), so its one default that matters is kept first. Its autoplay
//! switch is dropped: nogoji plays no media. Every window must get the
//! same string: windows that share a user data folder share one browser
//! process, and WebView2 refuses a second environment with other
//! arguments.

/// The browser arguments, for `WebviewWindowBuilder::additional_browser_args`.
/// - wry's default: no mini menu on selected text (msWebOOUI, msPdfOOUI)
///   and no SmartScreen lookups (msSmartScreenProtection).
/// - no background requests, component updates, Domain Reliability
///   reports, sync, hyperlink-auditing pings or phishing-model downloads.
/// - no proxy (so no WPAD lookup), and every host name except localhost
///   resolves to nothing. A debug build loads its dev server from
///   localhost. A release build's pages are at http://tauri.localhost,
///   which the rule maps to nothing too: wry answers those requests itself
///   (WebResourceRequested) before any name is resolved. Measured: every
///   window renders. Should a WebView2 or wry change resolve the name
///   first, every window would stay blank; the re-measurement above
///   catches that.
pub const BROWSER_ARGS: &str = concat!(
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
    " --disable-background-networking",
    " --disable-component-update",
    " --disable-domain-reliability",
    " --disable-sync",
    " --no-pings",
    " --disable-client-side-phishing-detection",
    " --no-proxy-server",
    " --host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost\"",
);

#[cfg(test)]
mod tests {
    use super::BROWSER_ARGS;

    /// The switches, split the way Chromium splits a command line: on
    /// spaces outside double quotes.
    fn switches() -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        for ch in BROWSER_ARGS.chars() {
            match ch {
                '"' => {
                    quoted = !quoted;
                    current.push(ch);
                }
                ' ' if !quoted => {
                    if !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            }
        }
        assert!(!quoted, "unbalanced quote");
        if !current.is_empty() {
            out.push(current);
        }
        out
    }

    #[test]
    fn wrys_default_features_come_first() {
        assert_eq!(
            switches()[0],
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"
        );
    }

    #[test]
    fn every_measured_switch_is_there_once() {
        let switches = switches();
        for expected in [
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-domain-reliability",
            "--disable-sync",
            "--no-pings",
            "--disable-client-side-phishing-detection",
            "--no-proxy-server",
            "--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost\"",
        ] {
            let count = switches.iter().filter(|s| *s == expected).count();
            assert_eq!(count, 1, "{expected}");
        }
        assert_eq!(switches.len(), 9, "{switches:?}");
    }

    #[test]
    fn features_are_disabled_in_one_switch_only() {
        // Chromium reads one --disable-features from what we pass (the
        // last one); a second one here would drop wry's. This guards only
        // our string, not what WebView2 adds itself.
        let count = switches()
            .iter()
            .filter(|s| s.starts_with("--disable-features="))
            .count();
        assert_eq!(count, 1);
    }
}
