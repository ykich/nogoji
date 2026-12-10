//! The first-run window's commands (capabilities/onboarding.json grants
//! these and nothing else). Names mirror `COMMAND` in ipc.ts. The window
//! polls `onboarding_progress` and `onboarding_accessibility`; it gets no
//! events and never fetches anything itself.

use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::{CommandError, Gate};
use crate::app_state::AppState;
use crate::download::assets::AssetId;
use crate::download::progress::Snapshot;
use crate::engine::Engine;
use crate::engine_state::EngineStatus;
use crate::notices;
use crate::platform::os;

/// What the consent part says. Mirrors `Status` in onboarding-choice.ts.
#[derive(Debug, Serialize)]
pub struct Status {
    /// False once the model worker has started (nothing to download).
    needed: bool,
    /// The files still to fetch, in download order.
    assets: Vec<AssetId>,
    /// Network bytes (the size shown as the download size).
    download_bytes: u64,
    /// Free space the job needs.
    peak_disk_bytes: u64,
    /// Files to fetch that would replace a file already there (of the
    /// wrong size), for the consent part.
    replaces: Vec<AssetId>,
    /// Where the files go (for the unsafe-destination message).
    models_dir: String,
    /// The proofread hotkey as shown to the user, e.g. `⌃⌥X`.
    hotkey: String,
}

/// Mirrors `Progress` in onboarding-choice.ts.
#[derive(Debug, Serialize)]
pub struct Progress {
    download: Snapshot,
    engine: EngineStatus,
    /// The models run on the CPU (no GPU found on Windows, or
    /// `gpu_enabled = false` in config.toml on any OS).
    cpu_only: bool,
    /// The reason is `gpu_enabled = false` (only with `cpu_only`).
    gpu_off_in_config: bool,
}

/// Plans again from the files on disk now (so a retry shows only what is
/// left), and starts the model worker if nothing is.
#[tauri::command]
pub fn onboarding_status(app: AppHandle) -> Status {
    let state = app.state::<AppState>();
    let plan = match super::refresh(&app) {
        Gate::Open(plan) => Some(plan),
        Gate::Closed => None,
    };
    Status {
        needed: plan.is_some(),
        assets: plan
            .as_ref()
            .map(|plan| plan.needed_ids())
            .unwrap_or_default(),
        download_bytes: plan.as_ref().map_or(0, |plan| plan.download_bytes()),
        peak_disk_bytes: plan.as_ref().map_or(0, |plan| plan.peak_disk_bytes()),
        replaces: plan.as_ref().map(super::replaced).unwrap_or_default(),
        models_dir: super::models_dir(&state.paths),
        hotkey: state.config().hotkey.label(),
    }
}

/// 「ダウンロードする」 / 「もう一度」. Refused while a download runs.
#[tauri::command]
pub fn onboarding_start(app: AppHandle) -> Result<Snapshot, CommandError> {
    super::start(&app)
}

#[tauri::command]
pub fn onboarding_progress(app: AppHandle) -> Progress {
    let engine = app.state::<Engine>();
    // Read once: both fields come from the same load.
    let cpu = engine.cpu_only();
    Progress {
        download: super::snapshot(&app),
        engine: engine.status(),
        cpu_only: cpu.runs_on_cpu(),
        gpu_off_in_config: cpu.gpu_off_in_config(),
    }
}

/// 「中止」. Refused when no download runs.
#[tauri::command]
pub fn onboarding_cancel(app: AppHandle) -> Result<(), CommandError> {
    super::cancel(&app)
}

/// Whether macOS trusts nogoji for Accessibility now.
#[tauri::command]
pub fn onboarding_accessibility() -> bool {
    os::input_permitted()
}

/// 「システム設定を開く」. `async`: it waits for `open` to return, which must
/// not hold the main thread.
#[tauri::command(async)]
pub fn onboarding_open_accessibility() {
    notices::open_accessibility_pane();
}

/// 「あとで」, 「閉じる」 and Esc. A running download goes on.
#[tauri::command]
pub fn onboarding_close(app: AppHandle) {
    super::window::hide(&app);
}
