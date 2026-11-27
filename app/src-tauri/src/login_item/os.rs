//! The real backend: tauri-plugin-autostart, plus where this executable
//! and the home folder are. The decisions are in `super`.

use std::path::PathBuf;

use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::{AutoLaunchManager, ManagerExt};

use super::{FailedStep, Launch, LoginItemSetting, LoginItems, Refresh};
use crate::log;

struct Autostart<'a>(&'a AutoLaunchManager);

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

/// The executable's canonical path (as the plugin stores it) and home.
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

pub fn read(app: &AppHandle) -> Result<LoginItemSetting, String> {
    super::read(&Autostart(&app.autolaunch()), cfg!(debug_assertions))
}

pub fn set(app: &AppHandle, enabled: bool) -> Result<bool, String> {
    let (exe, home) = paths(app)?;
    let launch = Launch {
        debug_build: cfg!(debug_assertions),
        exe: &exe,
        home: &home,
    };
    let now = super::set(&Autostart(&app.autolaunch()), &launch, enabled)?;
    log::line(&format!("login_item set to {now}"));
    Ok(now)
}

/// At startup; the outcome goes to the log only.
pub fn refresh_at_startup(app: &AppHandle) {
    let line = match paths(app) {
        Ok((exe, home)) => {
            let launch = Launch {
                debug_build: cfg!(debug_assertions),
                exe: &exe,
                home: &home,
            };
            super::refresh_at_startup(&Autostart(&app.autolaunch()), &launch).log_line()
        }
        // The error may quote the path: only the step goes to the log.
        Err(_) => Refresh::Failed(FailedStep::Locate).log_line(),
    };
    log::line(&line);
}
