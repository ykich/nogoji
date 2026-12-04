use std::cell::{Cell, RefCell};
use std::path::Path;

use super::*;
use crate::platform::os::autostart::LocationProblem;

const HOME: &str = "/Users/someone";
const INSTALLED: &str = "/Applications/nogoji.app/Contents/MacOS/nogoji";
const DOWNLOADED: &str = "/Users/someone/Downloads/nogoji.app/Contents/MacOS/nogoji";

fn release(exe: &str) -> Launch<'_> {
    Launch {
        debug_build: false,
        exe: Path::new(exe),
        home: Path::new(HOME),
    }
}

fn debug() -> Launch<'static> {
    Launch {
        debug_build: true,
        ..release(INSTALLED)
    }
}

/// Records calls; `fail` makes enable/disable fail, `stuck` makes them
/// succeed without changing the state.
#[derive(Default)]
struct Fake {
    enabled: Cell<bool>,
    fail: bool,
    stuck: bool,
    read_fails: bool,
    /// Errors quote a path with the user name, as auto-launch's do
    /// (e.g. `AppPathDoesntExist`).
    path_in_errors: bool,
    calls: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn on() -> Self {
        let fake = Self::default();
        fake.enabled.set(true);
        fake
    }

    fn error(&self, plain: &str) -> String {
        if self.path_in_errors {
            return format!("{plain}: {DOWNLOADED}");
        }
        plain.to_owned()
    }

    fn change(&self, name: &'static str, to: bool) -> Result<(), String> {
        self.calls.borrow_mut().push(name);
        if self.fail {
            return Err(self.error("denied"));
        }
        if !self.stuck {
            self.enabled.set(to);
        }
        Ok(())
    }
}

impl LoginItems for Fake {
    fn is_enabled(&self) -> Result<bool, String> {
        self.calls.borrow_mut().push("is_enabled");
        if self.read_fails {
            return Err(self.error("unreadable"));
        }
        Ok(self.enabled.get())
    }
    fn enable(&self) -> Result<(), String> {
        self.change("enable", true)
    }
    fn disable(&self) -> Result<(), String> {
        self.change("disable", false)
    }
}

#[test]
fn a_release_build_shows_what_the_os_reports() {
    let setting = read(&Fake::on(), false).unwrap();
    assert_eq!(
        setting,
        LoginItemSetting {
            available: true,
            enabled: true,
            note: None
        }
    );
}

#[test]
fn a_debug_build_never_asks_or_changes_the_os() {
    let fake = Fake::on();
    assert_eq!(read(&fake, true).unwrap(), DEV_BUILD);
    assert_eq!(set(&fake, &debug(), true), Err(DEV_BUILD_NOTE.to_owned()));
    assert_eq!(set(&fake, &debug(), false), Err(DEV_BUILD_NOTE.to_owned()));
    assert_eq!(refresh_at_startup(&fake, &debug()), Refresh::DevBuild);
    assert!(fake.calls.borrow().is_empty());
}

#[test]
fn turning_on_and_off_registers_and_removes() {
    let fake = Fake::default();
    assert_eq!(set(&fake, &release(INSTALLED), true), Ok(true));
    assert!(fake.enabled.get());
    assert_eq!(set(&fake, &release(INSTALLED), false), Ok(false));
    assert!(!fake.enabled.get());
    assert_eq!(
        *fake.calls.borrow(),
        ["enable", "is_enabled", "disable", "is_enabled"]
    );
}

#[test]
fn turning_on_outside_applications_is_refused_without_asking_the_os() {
    let fake = Fake::default();
    assert_eq!(
        set(&fake, &release(DOWNLOADED), true),
        Err(LocationProblem::NotInApplications.message().to_owned())
    );
    let unsafe_path = "/Applications/A&B/nogoji.app/Contents/MacOS/nogoji";
    assert_eq!(
        set(&fake, &release(unsafe_path), true),
        Err(LocationProblem::UnsafeCharacters.message().to_owned())
    );
    assert!(fake.calls.borrow().is_empty());
}

#[test]
fn turning_off_works_from_anywhere() {
    let fake = Fake::on();
    assert_eq!(set(&fake, &release(DOWNLOADED), false), Ok(false));
    assert!(!fake.enabled.get());
}

#[test]
fn a_failed_change_is_an_error_with_the_reason() {
    let fake = Fake {
        fail: true,
        ..Fake::default()
    };
    let error = set(&fake, &release(INSTALLED), true).unwrap_err();
    assert!(error.starts_with(&not_set(WHEN, None)), "{error}");
    assert!(error.ends_with("denied"), "{error}");
}

#[test]
fn a_change_the_os_did_not_keep_is_an_error() {
    let fake = Fake {
        stuck: true,
        ..Fake::default()
    };
    assert!(set(&fake, &release(INSTALLED), true).is_err());
}

#[test]
fn an_unreadable_state_is_an_error() {
    let fake = Fake {
        read_fails: true,
        ..Fake::default()
    };
    assert!(read(&fake, false).unwrap_err().ends_with("unreadable"));
}

#[test]
fn at_startup_an_enabled_item_is_written_again_for_the_current_place() {
    let fake = Fake::on();
    assert_eq!(
        refresh_at_startup(&fake, &release(INSTALLED)),
        Refresh::Rewritten
    );
    assert_eq!(*fake.calls.borrow(), ["is_enabled", "enable"]);
}

#[test]
fn at_startup_nothing_is_written_when_the_item_is_off() {
    let fake = Fake::default();
    assert_eq!(refresh_at_startup(&fake, &release(INSTALLED)), Refresh::Off);
    assert_eq!(*fake.calls.borrow(), ["is_enabled"]);
}

#[test]
fn at_startup_an_app_outside_applications_does_not_rewrite() {
    let fake = Fake::on();
    assert_eq!(
        refresh_at_startup(&fake, &release(DOWNLOADED)),
        Refresh::Kept(LocationProblem::NotInApplications)
    );
    assert_eq!(*fake.calls.borrow(), ["is_enabled"]);
}

#[test]
fn at_startup_failures_are_reported_for_the_log() {
    let unreadable = Fake {
        read_fails: true,
        ..Fake::on()
    };
    assert_eq!(
        refresh_at_startup(&unreadable, &release(INSTALLED)),
        Refresh::Failed(FailedStep::ReadState)
    );
    let denied = Fake {
        fail: true,
        ..Fake::on()
    };
    assert_eq!(
        refresh_at_startup(&denied, &release(INSTALLED)),
        Refresh::Failed(FailedStep::Rewrite)
    );
}

#[test]
fn every_startup_outcome_has_a_log_line_without_the_path() {
    for outcome in [
        Refresh::DevBuild,
        Refresh::Off,
        Refresh::Rewritten,
        Refresh::Kept(LocationProblem::NotInApplications),
        Refresh::Failed(FailedStep::ReadState),
        Refresh::Failed(FailedStep::Rewrite),
        Refresh::Failed(FailedStep::Locate),
    ] {
        let line = outcome.log_line();
        assert!(line.starts_with("login_item at startup: "), "{line}");
        assert!(!line.contains("/Applications"), "{line}");
    }
}

#[test]
fn startup_log_lines_never_quote_the_backend_error() {
    let unreadable = Fake {
        read_fails: true,
        path_in_errors: true,
        ..Fake::on()
    };
    let denied = Fake {
        fail: true,
        path_in_errors: true,
        ..Fake::on()
    };
    for fake in [unreadable, denied] {
        let line = refresh_at_startup(&fake, &release(INSTALLED)).log_line();
        assert!(line.contains("failed"), "{line}");
        assert!(!line.contains('/'), "{line}");
        assert!(!line.contains("someone"), "{line}");
    }
}

#[test]
fn the_plist_name_is_the_bundle_identifier() {
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    assert_eq!(conf["identifier"], LAUNCH_AGENT_NAME);
}

#[test]
fn the_macos_messages_say_login() {
    assert_eq!(
        read_failed(MACOS_WHEN, "e"),
        "ログイン時に起動するかどうかを読み取れませんでした。\ne"
    );
    assert_eq!(
        not_set(MACOS_WHEN, Some("e")),
        "ログイン時の起動を設定できませんでした。元の設定のままです。\ne"
    );
    assert_eq!(
        not_set(MACOS_WHEN, None),
        "ログイン時の起動を設定できませんでした。元の設定のままです。"
    );
    assert_eq!(
        not_confirmed(MACOS_WHEN, "e"),
        "ログイン時の起動を設定しましたが、確かめられませんでした。\ne"
    );
}

#[test]
fn the_windows_messages_say_sign_in() {
    assert_eq!(
        read_failed(WINDOWS_WHEN, "e"),
        "サインイン時に起動するかどうかを読み取れませんでした。\ne"
    );
    assert_eq!(
        not_set(WINDOWS_WHEN, None),
        "サインイン時の起動を設定できませんでした。元の設定のままです。"
    );
    assert_eq!(
        not_confirmed(WINDOWS_WHEN, "e"),
        "サインイン時の起動を設定しましたが、確かめられませんでした。\ne"
    );
}
