//! 「ログイン時に起動する」: the OS login item, not config.toml, is the
//! source of truth. It is read each time the settings window opens.
//!
//! On macOS the item is a LaunchAgent plist written by
//! tauri-plugin-autostart: `~/Library/LaunchAgents/<LAUNCH_AGENT_NAME>.plist`.
//! Its commands are not granted to any window; the settings window calls
//! the two commands in `commands.rs`, which go through [`read`] and [`set`].
//!
//! In debug builds (`pnpm tauri dev`) the item would point at the dev
//! binary, so nothing is read or changed there.
//!
//! Turning it on is refused unless the app is in an 「アプリケーション」
//! folder ([`autostart::location_check`]). At each release start, an item that is
//! on is written again, so the plist follows the app if it was replaced.

use std::path::Path;

use crate::platform::os::autostart::{self, LocationProblem};

pub mod os;

/// Plist file name and launchd Label. Same as the bundle identifier in
/// tauri.conf.json (checked by a test).
#[cfg(target_os = "macos")]
pub const LAUNCH_AGENT_NAME: &str = "dev.nogoji.desktop";

/// Shown under the disabled checkbox in debug builds.
pub const DEV_BUILD_NOTE: &str = "開発用の起動では使えません。";

/// When the item starts nogoji, as the messages say it: macOS logs in,
/// Windows signs in (サインイン).
#[cfg(any(target_os = "macos", test))]
const MACOS_WHEN: &str = "ログイン時";
#[cfg(any(windows, test))]
const WINDOWS_WHEN: &str = "サインイン時";
#[cfg(target_os = "macos")]
const WHEN: &str = MACOS_WHEN;
#[cfg(windows)]
const WHEN: &str = WINDOWS_WHEN;

fn read_failed(when: &str, error: &str) -> String {
    format!("{when}に起動するかどうかを読み取れませんでした。\n{error}")
}

/// The change did not take; `error` is the reason, when there is one.
fn not_set(when: &str, error: Option<&str>) -> String {
    let message = format!("{when}の起動を設定できませんでした。元の設定のままです。");
    match error {
        Some(error) => format!("{message}\n{error}"),
        None => message,
    }
}

fn not_confirmed(when: &str, error: &str) -> String {
    format!("{when}の起動を設定しましたが、確かめられませんでした。\n{error}")
}

/// What the login item backend can do. The real one is the autostart
/// plugin; tests use a fake so they never touch ~/Library/LaunchAgents.
pub trait LoginItems {
    fn is_enabled(&self) -> Result<bool, String>;
    fn enable(&self) -> Result<(), String>;
    fn disable(&self) -> Result<(), String>;
    /// The item is there and starts this executable (not another copy of
    /// nogoji), whether or not it is stopped. Only asked at startup, when
    /// the item is off or the location check failed, before its folder is
    /// checked for removal; false keeps it.
    fn points_here(&self) -> Result<bool, String>;
}

/// Mirrors `LoginItemSetting` in login-item-choice.ts.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoginItemSetting {
    /// False in debug builds: the checkbox is disabled.
    pub available: bool,
    pub enabled: bool,
    /// Why the checkbox is disabled, for the window.
    pub note: Option<&'static str>,
}

const DEV_BUILD: LoginItemSetting = LoginItemSetting {
    available: false,
    enabled: false,
    note: Some(DEV_BUILD_NOTE),
};

/// The state for the settings window. `debug_build` is
/// `cfg!(debug_assertions)`; then the OS is not asked.
pub fn read(items: &impl LoginItems, debug_build: bool) -> Result<LoginItemSetting, String> {
    if debug_build {
        return Ok(DEV_BUILD);
    }
    let enabled = items
        .is_enabled()
        .map_err(|error| read_failed(WHEN, &error))?;
    Ok(LoginItemSetting {
        available: true,
        enabled,
        note: None,
    })
}

/// The running nogoji, as the login item sees it.
#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    /// `cfg!(debug_assertions)`.
    pub debug_build: bool,
    /// Canonical path of the running executable (what the plist stores).
    pub exe: &'a Path,
    pub home: &'a Path,
}

impl Launch<'_> {
    fn location(&self) -> Result<(), LocationProblem> {
        autostart::location_check(self.exe, self.home)
    }

    /// Why an item already there for this executable is unsafe to keep,
    /// found on its own (see [`refresh_at_startup`]).
    #[cfg(windows)]
    fn unsafe_location(&self) -> Option<LocationProblem> {
        autostart::unsafe_location(self.exe)
    }

    /// No location is unsafe to keep on macOS.
    #[cfg(not(windows))]
    #[allow(clippy::unused_self)]
    fn unsafe_location(&self) -> Option<LocationProblem> {
        None
    }
}

/// Registers or removes the login item, then returns the state the OS now
/// reports. Refused in debug builds, whatever the window sent; turning it
/// on is also refused outside an 「アプリケーション」 folder.
pub fn set(items: &impl LoginItems, launch: &Launch, enabled: bool) -> Result<bool, String> {
    if launch.debug_build {
        return Err(DEV_BUILD_NOTE.to_owned());
    }
    if enabled {
        launch
            .location()
            .map_err(|problem| problem.message().to_owned())?;
    }
    let changed = if enabled {
        items.enable()
    } else {
        items.disable()
    };
    changed.map_err(|error| not_set(WHEN, Some(&error)))?;
    let now = items
        .is_enabled()
        .map_err(|error| not_confirmed(WHEN, &error))?;
    if now != enabled {
        return Err(not_set(WHEN, None));
    }
    Ok(now)
}

/// What [`refresh_at_startup`] did, for one log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    DevBuild,
    Off,
    Rewritten,
    /// On, but the app is not where it may be registered: left as it is.
    Kept(LocationProblem),
    /// Was on, but where the app is makes it unsafe to keep (see
    /// [`refresh_at_startup`]): turned off.
    Removed(LocationProblem),
    /// Was off (stopped in Task Manager) but still there, and unsafe to
    /// keep: removed, so starting it again there cannot run it.
    RemovedWhileOff(LocationProblem),
    Failed(FailedStep),
}

/// Which step failed. The backend's error text is not kept: it can quote
/// the executable's path, and so the user name (auto-launch's
/// `AppPathDoesntExist`, I/O errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedStep {
    /// Finding the executable or the home folder.
    Locate,
    ReadState,
    Rewrite,
    /// Reading whether the item starts this executable.
    CheckTarget,
    /// Turning off an item that is unsafe to keep.
    Remove,
}

impl Refresh {
    /// A fixed text per outcome: never a path or the backend's message.
    pub fn log_line(&self) -> String {
        let what = match self {
            Self::DevBuild => "skipped (debug build)".to_owned(),
            Self::Off => "off".to_owned(),
            Self::Rewritten => "on, rewritten for the current location".to_owned(),
            Self::Kept(problem) => format!("on, not rewritten ({problem:?})"),
            Self::Removed(problem) => format!("was on, turned off as unsafe ({problem:?})"),
            Self::RemovedWhileOff(problem) => {
                format!("was stopped, its entry removed as unsafe ({problem:?})")
            }
            Self::Failed(step) => format!("failed ({step:?})"),
        };
        format!("login_item at startup: {what}")
    }
}

/// When the item is on and the location check passes, writes it again so
/// it points at this executable (e.g. after nogoji.app was replaced).
/// Nothing is shown to the user. When the item is there for this
/// executable, on or off (on Windows: stopped in Task Manager, which can
/// start it again), and the folder check alone finds it unsafe to keep, it
/// is removed, whatever the location check said. On Windows that is a
/// folder others, or a sync service, may change, and a folder outside the
/// installer's default ones that could not be checked to the end (see
/// `autostart::unsafe_location`). Any other problem can be passing (in a
/// default folder, a permission not readable yet), or only refuses
/// turning it on, so the item is kept.
pub fn refresh_at_startup(items: &impl LoginItems, launch: &Launch) -> Refresh {
    refresh_with(
        items,
        launch.debug_build,
        || launch.location(),
        || launch.unsafe_location(),
    )
}

/// [`refresh_at_startup`] with the location check and the unsafe-folder
/// check given. The location check is asked only when the item is on; the
/// unsafe-folder check only when, besides, the item is there for this
/// executable and the location check failed, or when it is off but
/// still there for this executable.
fn refresh_with(
    items: &impl LoginItems,
    debug_build: bool,
    location: impl FnOnce() -> Result<(), LocationProblem>,
    unsafe_location: impl FnOnce() -> Option<LocationProblem>,
) -> Refresh {
    if debug_build {
        return Refresh::DevBuild;
    }
    match items.is_enabled() {
        Err(_) => Refresh::Failed(FailedStep::ReadState),
        Ok(false) => refresh_off(items, unsafe_location),
        Ok(true) => refresh_on(items, location, unsafe_location),
    }
}

fn refresh_on(
    items: &impl LoginItems,
    location: impl FnOnce() -> Result<(), LocationProblem>,
    unsafe_location: impl FnOnce() -> Option<LocationProblem>,
) -> Refresh {
    let Err(problem) = location() else {
        return match items.enable() {
            Ok(()) => Refresh::Rewritten,
            Err(_) => Refresh::Failed(FailedStep::Rewrite),
        };
    };
    // As another account (or with nobody to compare with), this HKCU is
    // not the signed-in user's: its item is not looked at. The Windows
    // backend's is_enabled checks the account first, so this is reached
    // only if the account changes between the two checks; it keeps the
    // item instead of failing in points_here.
    if account_problem(problem) {
        return Refresh::Kept(problem);
    }
    // An item for another copy (say, a safe install) is not this copy's
    // to remove.
    match items.points_here() {
        Ok(true) => {}
        Ok(false) => return Refresh::Kept(problem),
        Err(_) => return Refresh::Failed(FailedStep::CheckTarget),
    }
    // An unsafe folder the location check already found is not checked
    // again: a second look that fails to read must not keep the item.
    let found = if unsafe_problem(problem) {
        Some(problem)
    } else {
        unsafe_location()
    };
    match found {
        Some(unsafe_problem) => remove(items, Refresh::Removed(unsafe_problem)),
        None => Refresh::Kept(problem),
    }
}

/// A location problem about who nogoji runs as, not where it is (on
/// Windows; macOS has none).
fn account_problem(problem: LocationProblem) -> bool {
    #[cfg(windows)]
    {
        matches!(
            problem,
            LocationProblem::OtherAccount | LocationProblem::UserUnknown
        )
    }
    #[cfg(not(windows))]
    {
        let _ = problem;
        false
    }
}

/// A location problem that by itself makes an item unsafe to keep: others,
/// or a sync service, may change the folder (on Windows; never on macOS).
fn unsafe_problem(problem: LocationProblem) -> bool {
    #[cfg(windows)]
    {
        matches!(
            problem,
            LocationProblem::SharedFolder | LocationProblem::SyncedFolder
        )
    }
    #[cfg(not(windows))]
    {
        let _ = problem;
        false
    }
}

/// The folder is checked only for an item still there for this
/// executable, so an item that is simply off costs one read.
fn refresh_off(
    items: &impl LoginItems,
    unsafe_location: impl FnOnce() -> Option<LocationProblem>,
) -> Refresh {
    match items.points_here() {
        Ok(true) => {}
        Ok(false) => return Refresh::Off,
        Err(_) => return Refresh::Failed(FailedStep::CheckTarget),
    }
    match unsafe_location() {
        Some(problem) => remove(items, Refresh::RemovedWhileOff(problem)),
        None => Refresh::Off,
    }
}

fn remove(items: &impl LoginItems, done: Refresh) -> Refresh {
    match items.disable() {
        Ok(()) => done,
        Err(_) => Refresh::Failed(FailedStep::Remove),
    }
}

// The cases name macOS locations (/Applications, ~/Applications) and the
// macOS `LocationProblem` values.
#[cfg(all(test, target_os = "macos"))]
mod tests;

#[cfg(test)]
mod message_tests;

// The Windows-only refresh rule (an unsafe folder turns the item off).
#[cfg(all(test, windows))]
mod windows_tests;
