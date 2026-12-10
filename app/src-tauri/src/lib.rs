//! nogoji: menu-bar app that fixes typos in the selected text.
//! This step is the app shell; a dummy transform stands in for the models.

mod app_menu;
mod app_state;
mod commands;
mod config;
mod diffview;
mod download;
mod engine;
mod engine_state;
mod env;
mod feedback;
mod fsutil;
mod hotkey;
mod intent_fix_log;
mod licenses;
mod linecopy;
mod log;
mod login_item;
mod navigation;
mod notices;
mod onboarding;
mod paths;
mod placement;
mod platform;
mod quit;
mod romaji_log;
mod select_all;
mod session;
mod shortcut;
mod state;
mod strength;
mod textio;
mod transform;
mod tray;
mod ui_windows;
mod user_words;
mod window_size;

use std::process::ExitCode;

use tauri::{App, Builder, Manager, RunEvent, Wry};

use crate::app_state::AppState;
use crate::engine::{Engine, LoadSpec};
use crate::paths::AppPaths;
use crate::transform::DemoMode;

/// Windows only: call first in `main`, before anything else loads a DLL or
/// touches llama (see `platform::prepare_windows_process`). It runs before
/// `run` installs the panic hook; it logs only fixed text and error codes,
/// never user text.
#[cfg(windows)]
pub fn prepare_windows_process() {
    platform::prepare_windows_process();
}

/// Builds and runs the app. Returns only if startup fails.
pub fn run() -> ExitCode {
    // First, so no panic message (which may quote the user's text) reaches stderr.
    log::install_panic_hook();
    // First plugin: a second launch must exit before anything else is set up.
    let builder = with_autostart(
        single_instance(tauri::Builder::default()).plugin(tauri_plugin_dialog::init()),
    )
    .plugin(shortcut::plugin())
    .plugin(navigation::plugin())
    .manage(session::Controller::default())
    .menu(app_menu::build);
    let builder = with_commands(builder)
        .on_window_event(ui_windows::on_window_event)
        .setup(|app| setup(app));
    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(on_run_event);
            ExitCode::SUCCESS
        }
        Err(error) => {
            log::line(&format!("startup failed: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// Every command a window may call; each window's capability file grants
/// its own (build.rs declares the same list).
fn with_commands(builder: Builder<Wry>) -> Builder<Wry> {
    builder.invoke_handler(tauri::generate_handler![
        commands::proofread_view,
        commands::proofread_apply,
        commands::proofread_cancel,
        commands::proofread_record,
        commands::proofread_record_edits,
        commands::proofread_set_record_edits,
        commands::settings_get,
        commands::settings_set_hotkey,
        commands::settings_set_strength,
        commands::settings_set_select_all,
        commands::settings_set_kana_style,
        commands::settings_login_item,
        commands::settings_set_login_item,
        commands::settings_user_words,
        commands::settings_add_user_word,
        commands::settings_remove_user_word,
        commands::settings_show_licenses,
        commands::settings_close,
        commands::licenses_text,
        commands::licenses_close,
        onboarding::commands::onboarding_status,
        onboarding::commands::onboarding_start,
        onboarding::commands::onboarding_progress,
        onboarding::commands::onboarding_cancel,
        onboarding::commands::onboarding_accessibility,
        onboarding::commands::onboarding_open_accessibility,
        onboarding::commands::onboarding_close,
    ])
}

fn on_run_event(app: &tauri::AppHandle, event: RunEvent) {
    let RunEvent::ExitRequested { code, api, .. } = event else {
        return;
    };
    // The windows are only ever hidden; the app lives in the
    // menu bar until 「終了」 or Cmd+Q (which exit with a code).
    let prevent = match code {
        None => true,
        Some(code) => session::on_exit_requested(app, code),
    };
    if prevent {
        api.prevent_exit();
    }
}

/// Release builds only: the lock is a socket named after the bundle
/// identifier (`/tmp/dev_nogoji_desktop_si.sock`), shared by every build. In
/// debug builds it would make `pnpm tauri dev` (and test launches with
/// `NOGOJI_DATA_DIR`) exit silently while the installed app runs.
#[cfg(not(debug_assertions))]
fn single_instance(builder: Builder<Wry>) -> Builder<Wry> {
    builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        // Runs in the first instance. The arguments and folder are not used
        // or logged. Opening the app again shows the settings window.
        log::line("second launch: showing the settings window");
        let handle = app.clone();
        let shown = app.run_on_main_thread(move || ui_windows::show_settings(&handle));
        if let Err(error) = shown {
            log::line(&format!("second launch: could not show settings: {error}"));
        }
    }))
}

// Used only in release builds; this keeps cargo's unused-dependency
// warning quiet in debug builds.
#[cfg(debug_assertions)]
use tauri_plugin_single_instance as _;

#[cfg(debug_assertions)]
fn single_instance(builder: Builder<Wry>) -> Builder<Wry> {
    builder
}

/// tauri-plugin-autostart, on macOS only: Windows writes its HKCU Run value
/// itself (`platform::windows::autostart`). The plugin's own
/// commands are granted to no window (capabilities/*.json); the settings
/// window goes through `commands::settings_*login_item`.
fn with_autostart(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(
        tauri_plugin_autostart::Builder::new()
            .app_name(login_item::LAUNCH_AGENT_NAME)
            .macos_launcher(tauri_plugin_autostart::MacosLauncher::LaunchAgent)
            .build(),
    );
    builder
}

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    // Menu-bar only: no Dock icon, never frontmost on its own. (Tauri offers
    // activation policies only on macOS.)
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    let paths = app_paths(app)?;
    let loaded = config::load_or_create(&paths)?;
    // Before the model thread starts: nothing has touched llama yet.
    #[cfg(windows)]
    if !loaded.config.models.gpu_enabled {
        platform::turn_vulkan_off_by_config();
    }
    log::line(&format!(
        "config file={} created={} valid={}",
        paths.config_file.display(),
        loaded.created,
        loaded.problem.is_none()
    ));
    let demo = demo_enabled();
    let spec = LoadSpec {
        models: loaded.config.models.clone(),
        strength: loaded.config.strength,
        config_file: paths.config_file.clone(),
        user_words_file: paths.user_words_file.clone(),
        demo,
    };
    let targets = onboarding::download_targets(&spec.models, &paths.default_models_dir);
    let startup = onboarding::at_startup(onboarding::StartupFacts {
        demo,
        nothing_to_fetch: download::plan::plan(&targets).is_empty(),
        dialogs_off: notices::dialogs_off(),
        config_problem: loaded.problem.is_some(),
    });
    let config_file = spec.config_file.clone();
    let kana_style = loaded.config.kana_style;
    app.manage(AppState::new(paths, loaded.config));
    app.manage(Engine::new(demo, spec.strength, kana_style));
    let handle = app.handle();
    // Before the hotkey is registered: the hotkey handler reads it.
    let start_now = onboarding::manage(handle, targets, spec, startup);

    create_tray(handle, startup)?;
    ui_windows::create_at_startup(handle)?;
    if let Some(problem) = &loaded.problem {
        log::line(&format!("config problem: {problem}"));
        notices::config_problem(handle, &config_file, problem);
    }
    shortcut::register_at_startup(handle);
    login_item::os::refresh_at_startup(handle);
    log_ready(handle);
    // With files missing, the worker starts after the first-run download.
    onboarding::finish_setup(handle, startup, start_now);
    Ok(())
}

/// The menu-bar icon. 「モデルをダウンロード…」 while files are missing;
/// 「記録を Finder で表示」 with `feedback_enabled` (read once at startup:
/// config.toml changes take effect at the next launch).
fn create_tray(app: &tauri::AppHandle, startup: onboarding::Startup) -> tauri::Result<()> {
    let feedback_enabled = app.state::<AppState>().config().feedback_enabled;
    tray::create(
        app,
        startup != onboarding::Startup::StartEngine,
        feedback_enabled,
    )
}

/// `NOGOJI_DUMMY_TRANSFORM` replaces the models, in debug builds only.
fn demo_enabled() -> bool {
    let requested = env::flag_set(transform::DUMMY_TRANSFORM_ENV);
    match transform::demo_mode(requested, cfg!(debug_assertions)) {
        DemoMode::On => true,
        DemoMode::Off => false,
        DemoMode::IgnoredInRelease => {
            log::line(&format!(
                "{} is ignored in release builds; using the models",
                transform::DUMMY_TRANSFORM_ENV
            ));
            false
        }
    }
}

/// The real data folder, or the one in `NOGOJI_DATA_DIR` (for trying
/// nogoji without touching the real config; it then holds the models too).
fn app_paths(app: &App) -> Result<AppPaths, tauri::Error> {
    let resolver = app.path();
    let home = resolver.home_dir()?;
    let override_dir = paths::data_dir_override(std::env::var(paths::DATA_DIR_ENV).ok().as_deref());
    Ok(match override_dir {
        Some(data_dir) => {
            log::line(&format!("data dir overridden by {}", paths::DATA_DIR_ENV));
            AppPaths::in_data_dir(&data_dir, &home)
        }
        // Windows keeps the default models folder in the local root
        // (%LOCALAPPDATA%); on macOS both roots are Application Support.
        None => AppPaths::new(&resolver.data_dir()?, &resolver.local_data_dir()?, &home),
    })
}

fn log_ready(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    let config = state.config();
    log::line(&format!(
        "ready hotkey={} registered={} copy_timeout_ms={} restore_delay_ms={} paste_delay_ms={} models_dir={} strength={} romaji={} kana_style={} select_all_when_empty={} feedback_enabled={} accessibility={}",
        config.hotkey.canonical(),
        state.registered_hotkey().is_some(),
        config.copy_timeout.as_millis(),
        config.restore_delay.as_millis(),
        config.paste_delay.as_millis(),
        config.models_dir.display(),
        config.strength.as_str(),
        config.models.romaji_enabled,
        config.kana_style,
        config.select_all_when_empty,
        config.feedback_enabled,
        platform::os::input_permitted()
    ));
}
