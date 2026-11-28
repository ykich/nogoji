//! Declares the app's own commands so that Tauri generates an
//! `allow-<command>` permission for each. Without this, every window could
//! call every command; with it, each window gets only what its capability
//! file (capabilities/*.json) grants.

/// Must match `generate_handler!` in src/lib.rs.
const APP_COMMANDS: &[&str] = &[
    "proofread_view",
    "proofread_apply",
    "proofread_cancel",
    "proofread_record",
    "proofread_record_edits",
    "proofread_set_record_edits",
    "settings_get",
    "settings_set_hotkey",
    "settings_set_strength",
    "settings_set_select_all",
    "settings_set_kana_style",
    "settings_login_item",
    "settings_set_login_item",
    "settings_user_words",
    "settings_add_user_word",
    "settings_remove_user_word",
    "settings_show_licenses",
    "settings_close",
    "licenses_text",
    "licenses_close",
    "onboarding_status",
    "onboarding_start",
    "onboarding_progress",
    "onboarding_cancel",
    "onboarding_accessibility",
    "onboarding_open_accessibility",
    "onboarding_close",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(APP_COMMANDS);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    if let Err(error) = tauri_build::try_build(attributes) {
        eprintln!("tauri build script failed: {error:#}");
        std::process::exit(1);
    }
}
