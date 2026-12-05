//! The real backend, plus where this executable and the home folder are.
//! The decisions are in `super`.
//!
//! - macOS: tauri-plugin-autostart (a LaunchAgent plist).
//! - Windows: the Run value in HKCU only
//!   (`platform::os::autostart::SignInItem`), holding the executable's
//!   canonical path quoted (`platform::os::autostart::run_command`): the
//!   same path, found once per call, that the location check looked at.
//!   HKLM is never touched.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use super::{FailedStep, Launch, LoginItemSetting, LoginItems, Refresh};
use crate::log;

#[cfg(target_os = "macos")]
mod backend {
    use std::path::Path;

    use tauri::{AppHandle, State};
    use tauri_plugin_autostart::{AutoLaunchManager, ManagerExt};

    use super::LoginItems;

    pub struct Autostart<'a>(State<'a, AutoLaunchManager>);

    impl LoginItems for Autostart<'_> {
        fn is_enabled(&self) -> Result<bool, String> {
            self.0.is_enabled().map_err(|error| error.to_string())
        }
        fn enable(&self) -> Result<(), String> {
            self.0.enable().map_err(|error| error.to_string())
        }
        fn disable(&self) -> Result<(), String> {
            self.0.disable().map_err(|error| error.to_string())
        }
        /// No location is unsafe to keep on macOS, so nothing is ever
        /// removed: false keeps the item as it is.
        fn points_here(&self) -> Result<bool, String> {
            Ok(false)
        }
    }

    /// The plugin finds the executable itself.
    pub fn items<'a>(app: &'a AppHandle, _exe: Option<&Path>) -> Autostart<'a> {
        Autostart(app.autolaunch())
    }
}

#[cfg(windows)]
mod backend {
    use std::path::Path;

    use tauri::AppHandle;

    use super::LoginItems;
    use crate::platform::os::autostart::{account_check, run_command, LocationProblem, SignInItem};

    /// The Run value, with the command for `exe` when it was given and
    /// can be written. Reading and turning off need no command, so a path
    /// the value cannot hold still lets the setting be read and turned off.
    pub struct RunValue {
        item: SignInItem,
        command: Option<String>,
    }

    /// Every call first makes sure nogoji runs as the signed-in user: as
    /// another account, its HKCU is that account's, and its item is
    /// neither shown nor changed.
    impl LoginItems for RunValue {
        fn is_enabled(&self) -> Result<bool, String> {
            signed_in_user()?;
            self.item.is_enabled()
        }
        fn enable(&self) -> Result<(), String> {
            signed_in_user()?;
            let command = self
                .command
                .as_deref()
                .ok_or_else(|| LocationProblem::UnusablePath.message().to_owned())?;
            self.item.enable(command)
        }
        fn disable(&self) -> Result<(), String> {
            signed_in_user()?;
            self.item.disable()
        }
        /// Without a command (a path the value cannot hold) the item
        /// cannot be this copy's.
        fn points_here(&self) -> Result<bool, String> {
            signed_in_user()?;
            match self.command.as_deref() {
                Some(command) => self.item.holds(command),
                None => Ok(false),
            }
        }
    }

    fn signed_in_user() -> Result<(), String> {
        account_check().map_err(|problem| problem.message().to_owned())
    }

    /// `exe`: the canonical path the location check was given, if any.
    pub fn items(_app: &AppHandle, exe: Option<&Path>) -> RunValue {
        RunValue {
            item: SignInItem::new(),
            command: exe.and_then(run_command),
        }
    }
}

/// The executable's canonical path and home, for the location check and
/// (on Windows) the value written: found once per call.
fn paths(app: &AppHandle) -> Result<(PathBuf, PathBuf), String> {
    let exe = std::env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .map_err(|error| format!("nogoji の場所を調べられませんでした。\n{error}"))?;
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("ホームフォルダを調べられませんでした。\n{error}"))?;
    Ok((exe, home))
}

fn launch<'a>(exe: &'a Path, home: &'a Path) -> Launch<'a> {
    Launch {
        debug_build: cfg!(debug_assertions),
        exe,
        home,
    }
}

pub fn read(app: &AppHandle) -> Result<LoginItemSetting, String> {
    super::read(&backend::items(app, None), cfg!(debug_assertions))
}

pub fn set(app: &AppHandle, enabled: bool) -> Result<bool, String> {
    let (exe, home) = paths(app)?;
    let items = backend::items(app, Some(&exe));
    let now = super::set(&items, &launch(&exe, &home), enabled)?;
    log::line(&format!("login_item set to {now}"));
    Ok(now)
}

/// At startup; the outcome goes to the log only.
pub fn refresh_at_startup(app: &AppHandle) {
    let line = match paths(app) {
        Ok((exe, home)) => {
            let items = backend::items(app, Some(&exe));
            super::refresh_at_startup(&items, &launch(&exe, &home)).log_line()
        }
        // The error may quote the path: only the step goes to the log.
        Err(_) => Refresh::Failed(FailedStep::Locate).log_line(),
    };
    log::line(&line);
}
