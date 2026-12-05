//! The real backend, plus where this executable and the home folder are.
//! The decisions are in `super`.
//!
//! - macOS: tauri-plugin-autostart (a LaunchAgent plist).
//! - Windows: auto-launch directly, writing HKCU's Run key only
//!   (`CurrentUser` mode), with the executable's canonical path quoted
//!   (`platform::os::autostart::run_command`); the plugin would try HKLM
//!   first and write the path unquoted. auto-launch still reads HKLM and
//!   tries to delete its value there, so: only the HKCU value counts as
//!   on, and an elevated nogoji (which could delete the HKLM value, and
//!   whose HKCU may be another account's) changes nothing.

use std::path::PathBuf;

use tauri::{AppHandle, Manager};

use super::{FailedStep, Launch, LoginItemSetting, LoginItems, Refresh};
use crate::log;

#[cfg(target_os = "macos")]
mod backend {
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
    }

    pub fn items(app: &AppHandle) -> Result<Autostart<'_>, String> {
        Ok(Autostart(app.autolaunch()))
    }
}

#[cfg(windows)]
mod backend {
    use std::path::PathBuf;

    use auto_launch::{AutoLaunch, AutoLaunchBuilder, WindowsEnableMode};
    use tauri::AppHandle;

    use super::{canonical_exe, LoginItems};
    use crate::platform::os::autostart::{
        changes_allowed, run_command, run_value_exists, RUN_VALUE_NAME,
    };

    /// Reading and removing the value need only its name; auto-launch
    /// still wants a command, which they never write.
    const NO_COMMAND: &str = "";

    /// The Run value for the running executable. The command (the same
    /// canonical path the location check looks at, quoted) is made only
    /// when the value is written, so a path it cannot hold still lets the
    /// setting be read and turned off.
    pub struct RunValue {
        exe: PathBuf,
    }

    fn launch(command: &str) -> Result<AutoLaunch, String> {
        AutoLaunchBuilder::new()
            .set_app_name(RUN_VALUE_NAME)
            .set_app_path(command)
            .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
            .build()
            .map_err(|error| error.to_string())
    }

    impl LoginItems for RunValue {
        /// HKCU's value, and not turned off in Task Manager.
        fn is_enabled(&self) -> Result<bool, String> {
            if !run_value_exists()? {
                return Ok(false);
            }
            launch(NO_COMMAND)?
                .is_enabled()
                .map_err(|error| error.to_string())
        }
        fn enable(&self) -> Result<(), String> {
            changes_allowed()?;
            let command = run_command(&self.exe).ok_or_else(|| {
                "nogoji の場所が長すぎるか、使えない文字が入っているため、サインイン時に起動できません。"
                    .to_owned()
            })?;
            launch(&command)?
                .enable()
                .map_err(|error| error.to_string())
        }
        fn disable(&self) -> Result<(), String> {
            changes_allowed()?;
            launch(NO_COMMAND)?
                .disable()
                .map_err(|error| error.to_string())
        }
    }

    pub fn items(_app: &AppHandle) -> Result<RunValue, String> {
        Ok(RunValue {
            exe: canonical_exe()?,
        })
    }
}

/// The running executable's canonical path.
fn canonical_exe() -> Result<PathBuf, String> {
    std::env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .map_err(|error| format!("nogoji の場所を調べられませんでした。\n{error}"))
}

/// The executable's canonical path and home, for the location check.
fn paths(app: &AppHandle) -> Result<(PathBuf, PathBuf), String> {
    let exe = canonical_exe()?;
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("ホームフォルダを調べられませんでした。\n{error}"))?;
    Ok((exe, home))
}

pub fn read(app: &AppHandle) -> Result<LoginItemSetting, String> {
    super::read(&backend::items(app)?, cfg!(debug_assertions))
}

pub fn set(app: &AppHandle, enabled: bool) -> Result<bool, String> {
    let (exe, home) = paths(app)?;
    let launch = Launch {
        debug_build: cfg!(debug_assertions),
        exe: &exe,
        home: &home,
    };
    let now = super::set(&backend::items(app)?, &launch, enabled)?;
    log::line(&format!("login_item set to {now}"));
    Ok(now)
}

/// At startup; the outcome goes to the log only.
pub fn refresh_at_startup(app: &AppHandle) {
    let line = match paths(app).and_then(|paths| Ok((paths, backend::items(app)?))) {
        Ok(((exe, home), items)) => {
            let launch = Launch {
                debug_build: cfg!(debug_assertions),
                exe: &exe,
                home: &home,
            };
            super::refresh_at_startup(&items, &launch).log_line()
        }
        // The error may quote the path: only the step goes to the log.
        Err(_) => Refresh::Failed(FailedStep::Locate).log_line(),
    };
    log::line(&line);
}
