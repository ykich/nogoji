use super::*;
use crate::paths::absolute_for_test;

fn paths() -> AppPaths {
    let data = Path::new("/Users/u/Library/Application Support");
    AppPaths::new(data, data, Path::new("/Users/u"))
}

/// Paths under a fresh temporary directory, for the file tests.
pub(super) fn temp_paths(name: &str) -> AppPaths {
    let root =
        std::env::temp_dir().join(format!("nogoji-config-test-{name}-{}", std::process::id()));
    if root.exists() {
        std::fs::remove_dir_all(&root).expect("clean old test dir");
    }
    AppPaths::new(&root, &root, &root.join("home"))
}

pub(super) fn cleanup(paths: &AppPaths) {
    let root = paths.data_dir.parent().expect("test root");
    std::fs::remove_dir_all(root).expect("cleanup");
}

fn hotkey(text: &str) -> Hotkey {
    Hotkey::parse(text).expect("valid hotkey")
}

#[test]
fn empty_file_gives_the_documented_defaults() {
    let config = parse("", &paths()).expect("defaults");
    #[cfg(target_os = "macos")]
    assert_eq!(DEFAULT_HOTKEY, "Ctrl+Option+X");
    assert_eq!(config.hotkey, hotkey(DEFAULT_HOTKEY));
    assert_eq!(config.copy_timeout, Duration::from_millis(500));
    assert_eq!(config.restore_delay, Duration::from_millis(300));
    assert_eq!(config.paste_delay, Duration::from_millis(100));
    assert_eq!(
        config.models_dir,
        Path::new("/Users/u/Library/Application Support/nogoji/models")
    );
}

#[test]
fn default_text_parses_to_the_defaults() {
    let from_template = parse(&default_text(), &paths()).expect("template");
    assert_eq!(from_template, Config::defaults(&paths()).expect("defaults"));
}

#[test]
fn all_keys_are_applied() {
    let models_dir = absolute_for_test("Volumes/models");
    let text = format!(
        r#"
hotkey = "Cmd+Shift+J"
copy_timeout_ms = 800
restore_delay_ms = 0
paste_delay_ms = 250
models_dir = "{models_dir}"
"#
    );
    let config = parse(&text, &paths()).expect("valid");
    assert_eq!(config.hotkey, hotkey("Cmd+Shift+J"));
    assert_eq!(config.copy_timeout, Duration::from_millis(800));
    assert_eq!(config.restore_delay, Duration::ZERO);
    assert_eq!(config.paste_delay, Duration::from_millis(250));
    assert_eq!(config.models_dir, Path::new(&models_dir));
}

#[test]
fn tilde_in_models_dir_expands_to_home() {
    let config = parse(r#"models_dir = "~/nogoji-models""#, &paths()).expect("valid");
    assert_eq!(config.models_dir, Path::new("/Users/u/nogoji-models"));
}

#[test]
fn a_lone_tilde_in_models_dir_is_home() {
    let config = parse(r#"models_dir = "~""#, &paths()).expect("valid");
    assert_eq!(config.models_dir, Path::new("/Users/u"));
}

#[test]
fn relative_models_dir_is_rejected() {
    for value in ["models", "./models", "../x", "~other/models"] {
        let text = format!("models_dir = \"{value}\"");
        let error = parse(&text, &paths()).expect_err(value);
        assert!(
            matches!(error, ConfigError::RelativeModelsDir(_)),
            "{value}"
        );
        assert!(error.to_string().contains("models_dir"), "{value}");
    }
}

#[test]
fn model_files_default_to_the_known_names_in_models_dir() {
    let config = parse("", &paths()).expect("defaults");
    let base = Path::new("/Users/u/Library/Application Support/nogoji/models");
    assert_eq!(
        config.models.zenz_model,
        base.join("zenz-v3.2-small-Q5_K_M.gguf")
    );
    assert_eq!(
        config.models.q_model,
        base.join("nogoji-proofread-v1-Q8_0.gguf")
    );
    assert_eq!(config.models.sudachi_dict, base.join("system.dic"));
    assert!(config.models.stage2_enabled);
}

#[test]
fn model_file_names_are_relative_to_models_dir_or_absolute() {
    let models_dir = absolute_for_test("Volumes/m");
    let q_model = absolute_for_test("opt/q.gguf");
    let text = format!(
        r#"
models_dir = "{models_dir}"
zenz_model = "zenz/z.gguf"
q_model = "{q_model}"
sudachi_dict = "~/dic/system.dic"
stage2_enabled = false
"#
    );
    let models = parse(&text, &paths()).expect("valid").models;
    assert_eq!(
        models.zenz_model,
        Path::new(&absolute_for_test("Volumes/m/zenz/z.gguf"))
    );
    assert_eq!(models.q_model, Path::new(&q_model));
    assert_eq!(models.sudachi_dict, Path::new("/Users/u/dic/system.dic"));
    assert!(!models.stage2_enabled);
}

#[test]
fn empty_model_file_names_are_rejected_with_the_key() {
    for key in ["zenz_model", "q_model", "sudachi_dict"] {
        let error = parse(&format!("{key} = \" \""), &paths()).expect_err(key);
        assert!(
            matches!(error, ConfigError::EmptyModelFile(k) if k == key),
            "{key}"
        );
        assert!(error.to_string().contains(key));
    }
}

#[test]
fn stage2_enabled_must_be_a_boolean() {
    assert!(matches!(
        parse(r#"stage2_enabled = "no""#, &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

#[test]
fn empty_models_dir_is_rejected() {
    assert!(matches!(
        parse(r#"models_dir = "  ""#, &paths()),
        Err(ConfigError::EmptyModelsDir)
    ));
}

#[test]
fn broken_toml_is_a_syntax_error() {
    assert!(matches!(
        parse("hotkey = ", &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

#[test]
fn wrong_types_are_rejected() {
    for text in [
        "copy_timeout_ms = \"fast\"",
        "copy_timeout_ms = -1",
        "paste_delay_ms = 1.5",
        "hotkey = 3",
    ] {
        assert!(
            matches!(parse(text, &paths()), Err(ConfigError::Syntax(_))),
            "{text}"
        );
    }
}

#[test]
fn unknown_keys_are_rejected_so_typos_are_noticed() {
    let error = parse("copy_timeout = 500", &paths()).expect_err("unknown key");
    assert!(error.to_string().contains("copy_timeout"));
}

#[test]
fn out_of_range_values_name_the_key_and_the_range() {
    let error = parse("copy_timeout_ms = 10", &paths()).expect_err("too small");
    let message = error.to_string();
    assert!(message.contains("copy_timeout_ms"));
    assert!(message.contains("50"));
    assert!(message.contains("5000"));
    assert!(parse("restore_delay_ms = 5001", &paths()).is_err());
    assert!(parse("paste_delay_ms = 5001", &paths()).is_err());
    assert!(parse("copy_timeout_ms = 50", &paths()).is_ok());
    assert!(parse("restore_delay_ms = 5000", &paths()).is_ok());
}

#[test]
fn invalid_hotkey_reports_the_value_and_the_reason() {
    let error = parse(r#"hotkey = "Shift+X""#, &paths()).expect_err("no modifier");
    assert!(matches!(
        &error,
        ConfigError::Hotkey {
            reason: HotkeyError::NoModifier,
            ..
        }
    ));
    assert!(error.to_string().contains("Shift+X"));
}

/// Cmd+Shift+J as config.toml gets it on this OS (see `Hotkey::canonical`).
#[cfg(target_os = "macos")]
const WRITTEN_J: &str = "\"Shift+Cmd+J\"";
#[cfg(windows)]
const WRITTEN_J: &str = "\"Shift+Super+J\"";

#[test]
fn with_hotkey_changes_only_the_hotkey() {
    let original = default_text();
    let updated = with_hotkey(&original, &hotkey("Cmd+Shift+KeyJ")).expect("update");
    assert!(updated.contains(&format!("hotkey = {WRITTEN_J}")));
    assert_eq!(
        updated.replace(WRITTEN_J, &format!("\"{DEFAULT_HOTKEY}\"")),
        original
    );
    let config = parse(&updated, &paths()).expect("still valid");
    assert_eq!(config.hotkey, hotkey("Cmd+Shift+J"));
}

#[test]
fn with_hotkey_adds_the_key_when_absent() {
    let updated = with_hotkey(
        "# only a comment\npaste_delay_ms = 200\n",
        &hotkey("Ctrl+Option+G"),
    )
    .expect("update");
    assert!(updated.contains("# only a comment"));
    let config = parse(&updated, &paths()).expect("valid");
    assert_eq!(config.hotkey, hotkey("Ctrl+Option+G"));
    assert_eq!(config.paste_delay, Duration::from_millis(200));
}

#[test]
fn first_launch_creates_the_file_and_the_models_dir() {
    let paths = temp_paths("create");
    let loaded = load_or_create(&paths).expect("load");
    assert!(loaded.created);
    assert!(loaded.problem.is_none());
    assert_eq!(loaded.config, Config::defaults(&paths).expect("defaults"));
    let written = std::fs::read_to_string(&paths.config_file).expect("file exists");
    assert_eq!(written, default_text());
    assert!(paths.default_models_dir.is_dir());

    let again = load_or_create(&paths).expect("second load");
    assert!(!again.created);
    assert!(again.problem.is_none());
    cleanup(&paths);
}

#[test]
fn invalid_file_is_reported_left_untouched_and_defaults_are_used() {
    let paths = temp_paths("invalid");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    let broken = "copy_timeout_ms = 1\n";
    std::fs::write(&paths.config_file, broken).expect("write");

    let loaded = load_or_create(&paths).expect("load");
    assert!(matches!(
        loaded.problem,
        Some(ConfigError::OutOfRange { .. })
    ));
    // Fail-safe: with the file unreadable, hand corrections are not recorded.
    let expected = Config {
        record_edits: false,
        ..Config::defaults(&paths).expect("defaults")
    };
    assert_eq!(loaded.config, expected);
    assert_eq!(
        std::fs::read_to_string(&paths.config_file).expect("read"),
        broken
    );
    cleanup(&paths);
}

#[test]
fn save_hotkey_keeps_the_rest_of_a_valid_file() {
    let paths = temp_paths("save");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "# mine\npaste_delay_ms = 200\n").expect("write");

    save_hotkey(&paths, &hotkey("Cmd+Shift+J")).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(text.contains("# mine"));
    let config = parse(&text, &paths).expect("valid");
    assert_eq!(config.hotkey, hotkey("Cmd+Shift+J"));
    assert_eq!(config.paste_delay, Duration::from_millis(200));
    assert!(!paths.config_file.with_extension("toml.tmp").exists());
    cleanup(&paths);
}

#[cfg(unix)]
#[test]
fn save_hotkey_refuses_a_symlinked_config_and_keeps_the_target() {
    let paths = temp_paths("symlink");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    let managed = paths.data_dir.join("managed.toml");
    std::fs::write(&managed, "# managed by chezmoi\n").expect("write");
    std::os::unix::fs::symlink(&managed, &paths.config_file).expect("link");

    let error = save_hotkey(&paths, &hotkey("Cmd+Shift+J")).expect_err("refused");
    assert!(matches!(error, ConfigError::Symlink(_)));
    assert_eq!(
        std::fs::read_to_string(&managed).expect("read"),
        "# managed by chezmoi\n"
    );
    cleanup(&paths);
}

#[cfg(unix)]
#[test]
fn created_files_and_folders_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let paths = temp_paths("modes");
    load_or_create(&paths).expect("load");
    let mode = |path: &Path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&paths.config_file), 0o600);
    assert_eq!(mode(&paths.data_dir), 0o700);
    assert_eq!(mode(&paths.default_models_dir), 0o700);
    cleanup(&paths);
}

#[cfg(unix)]
#[test]
fn existing_own_folders_are_tightened_on_load() {
    use std::os::unix::fs::PermissionsExt;
    let paths = temp_paths("tighten");
    std::fs::create_dir_all(&paths.default_models_dir).expect("dirs");
    for dir in [&paths.data_dir, &paths.default_models_dir] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    std::fs::write(&paths.config_file, "").expect("write");
    load_or_create(&paths).expect("load");
    let mode = |path: &Path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&paths.data_dir), 0o700);
    assert_eq!(mode(&paths.default_models_dir), 0o700);
    cleanup(&paths);
}

#[cfg(windows)]
#[test]
fn save_hotkey_refuses_a_symlinked_config_and_keeps_the_target() {
    use crate::platform::os::fs::testing::symlink_file;
    let paths = temp_paths("win-symlink");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    let managed = paths.data_dir.join("managed.toml");
    std::fs::write(&managed, "# managed by chezmoi\n").expect("write");
    if symlink_file(&paths.config_file, &managed) {
        let error = save_hotkey(&paths, &hotkey("Ctrl+Shift+J")).expect_err("refused");
        assert!(matches!(error, ConfigError::Symlink(_)), "{error}");
        assert_eq!(
            std::fs::read_to_string(&managed).expect("read"),
            "# managed by chezmoi\n"
        );
    }
    cleanup(&paths);
}

#[cfg(windows)]
#[test]
fn created_files_and_folders_are_owner_only() {
    use crate::platform::os::fs::testing::{open_to_others, others, owner_only};
    let paths = temp_paths("win-acl");
    let root = paths.data_dir.parent().expect("test root");
    std::fs::create_dir_all(root).expect("dir");
    open_to_others(root);
    load_or_create(&paths).expect("load");
    for path in [
        &paths.config_file,
        &paths.data_dir,
        &paths.default_models_dir,
    ] {
        assert!(owner_only(path), "{}: {:?}", path.display(), others(path));
    }
    cleanup(&paths);
}

/// `temp_paths(name)` with its root made private (whatever the umask), a
/// folder `parent` in it with `mode`, and a config.toml whose `models_dir`
/// is `parent/models` (not there yet).
#[cfg(unix)]
fn chosen_models_dir(name: &str, mode: u32) -> (AppPaths, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let paths = temp_paths(name);
    let root = paths.data_dir.parent().expect("test root").to_path_buf();
    let parent = root.join("parent");
    std::fs::create_dir_all(&parent).expect("dirs");
    std::fs::create_dir_all(&paths.data_dir).expect("data dir");
    for (dir, mode) in [(&root, 0o700), (&paths.data_dir, 0o700), (&parent, mode)] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }
    let models_dir = parent.join("models");
    let text = format!("models_dir = \"{}\"\n", models_dir.display());
    std::fs::write(&paths.config_file, text).expect("write");
    (paths, models_dir)
}

#[cfg(unix)]
#[test]
fn a_chosen_models_dir_is_not_made_where_others_could_replace_it() {
    let (paths, models_dir) = chosen_models_dir("chosen-open", 0o777);
    let loaded = load_or_create(&paths).expect("load");
    assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
    assert_eq!(loaded.config.models_dir, models_dir);
    assert!(!models_dir.exists());
    cleanup(&paths);
}

#[cfg(unix)]
#[test]
fn a_chosen_models_dir_in_a_kept_folder_is_made_private() {
    use std::os::unix::fs::PermissionsExt;
    let (paths, models_dir) = chosen_models_dir("chosen-kept", 0o700);
    let loaded = load_or_create(&paths).expect("load");
    assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
    assert_eq!(loaded.config.models_dir, models_dir);
    let mode = std::fs::metadata(&models_dir)
        .expect("made")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    cleanup(&paths);
}

/// The paths of `temp_paths(name)`, with the default models folder under
/// a root of its own, as on Windows (`%LOCALAPPDATA%\nogoji\models`).
fn models_apart(name: &str) -> AppPaths {
    let paths = temp_paths(name);
    let root = paths.data_dir.parent().expect("test root");
    AppPaths {
        default_models_dir: root.join("local").join("nogoji").join("models"),
        ..paths
    }
}

#[cfg(unix)]
#[test]
fn the_parent_of_a_default_models_folder_apart_is_tightened_too() {
    use std::os::unix::fs::PermissionsExt;
    let paths = models_apart("models-apart");
    let parent = paths.default_models_dir.parent().expect("parent");
    std::fs::create_dir_all(parent).expect("dirs");
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    load_or_create(&paths).expect("load");
    for dir in [parent, &paths.default_models_dir] {
        let mode = std::fs::metadata(dir)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{}", dir.display());
    }
    cleanup(&paths);
}

#[cfg(windows)]
#[test]
fn the_parent_of_a_default_models_folder_apart_is_made_owner_only_too() {
    use crate::platform::os::fs::testing::{open_to_others, others, owner_only};
    let paths = models_apart("win-models-apart");
    let parent = paths.default_models_dir.parent().expect("parent");
    std::fs::create_dir_all(parent).expect("dirs");
    open_to_others(parent);
    load_or_create(&paths).expect("load");
    for dir in [parent, paths.default_models_dir.as_path()] {
        assert!(owner_only(dir), "{}: {:?}", dir.display(), others(dir));
    }
    cleanup(&paths);
}

#[cfg(windows)]
#[test]
fn existing_own_folders_are_made_owner_only_on_load() {
    use crate::platform::os::fs::testing::{open_to_others, others, owner_only};
    let paths = temp_paths("win-tighten");
    std::fs::create_dir_all(&paths.default_models_dir).expect("dirs");
    for dir in [&paths.data_dir, &paths.default_models_dir] {
        open_to_others(dir);
    }
    std::fs::write(&paths.config_file, "").expect("write");
    load_or_create(&paths).expect("load");
    for dir in [&paths.data_dir, &paths.default_models_dir] {
        assert!(owner_only(dir), "{}: {:?}", dir.display(), others(dir));
    }
    cleanup(&paths);
}

#[test]
fn save_hotkey_backs_up_an_invalid_file_before_replacing_it() {
    let paths = temp_paths("backup");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "not toml at all = = =").expect("write");

    save_hotkey(&paths, &hotkey("Ctrl+Option+G")).expect("save");
    let backup = paths.config_file.with_extension(BACKUP_EXTENSION);
    assert_eq!(
        std::fs::read_to_string(backup).expect("backup"),
        "not toml at all = = ="
    );
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert_eq!(
        parse(&text, &paths).expect("valid").hotkey,
        hotkey("Ctrl+Option+G")
    );
    cleanup(&paths);
}

#[test]
fn strength_defaults_to_strong() {
    // Also an existing config.toml written before the key existed.
    let config = parse("hotkey = \"Ctrl+Option+X\"\n", &paths()).expect("defaults");
    assert_eq!(config.strength, Strength::Strong);
}

#[test]
fn a_file_that_says_conservative_keeps_it() {
    let config = parse(r#"strength = "conservative""#, &paths()).expect("valid");
    assert_eq!(config.strength, Strength::Conservative);
}

#[test]
fn a_new_file_is_written_with_strong() {
    let text = default_text();
    assert!(text.contains("strength = \"strong\""), "{text}");
    assert_eq!(
        parse(&text, &paths()).expect("valid").strength,
        Strength::Strong
    );
}

#[test]
fn strength_can_be_strong() {
    let config = parse(r#"strength = "strong""#, &paths()).expect("valid");
    assert_eq!(config.strength, Strength::Strong);
}

#[test]
fn an_unknown_strength_names_the_value_and_the_choices() {
    let error = parse(r#"strength = "medium""#, &paths()).expect_err("unknown");
    assert!(matches!(&error, ConfigError::Strength(value) if value == "medium"));
    let message = error.to_string();
    assert!(
        message.contains("medium")
            && message.contains("conservative")
            && message.contains("strong"),
        "{message}"
    );
}

#[test]
fn with_strength_changes_only_the_strength() {
    let original = default_text();
    let updated = with_strength(&original, Strength::Conservative).expect("update");
    assert_eq!(
        updated.replace("strength = \"conservative\"", "strength = \"strong\""),
        original
    );
    assert_eq!(
        parse(&updated, &paths()).expect("valid").strength,
        Strength::Conservative
    );
}

#[test]
fn save_strength_keeps_the_rest_of_the_file() {
    let paths = temp_paths("strength");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "# mine\nhotkey = \"Cmd+Shift+J\"\n").expect("write");
    save_strength(&paths, Strength::Strong).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(text.contains("# mine"));
    let config = parse(&text, &paths).expect("valid");
    assert_eq!(config.strength, Strength::Strong);
    assert_eq!(config.hotkey, hotkey("Cmd+Shift+J"));
    cleanup(&paths);
}

#[test]
fn romaji_stage_is_on_by_default_and_can_be_turned_off() {
    assert!(parse("", &paths()).expect("defaults").models.romaji_enabled);
    let off = parse("romaji_enabled = false", &paths()).expect("valid");
    assert!(!off.models.romaji_enabled);
    assert!(matches!(
        parse(r#"romaji_enabled = "no""#, &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

/// Files written before the key existed keep using the GPU.
#[test]
fn gpu_is_on_by_default_and_can_be_turned_off() {
    assert!(parse("", &paths()).expect("defaults").models.gpu_enabled);
    let off = parse("gpu_enabled = false", &paths()).expect("valid");
    assert!(!off.models.gpu_enabled);
    for invalid in [r#"gpu_enabled = "no""#, "gpu_enabled = 0"] {
        assert!(
            matches!(parse(invalid, &paths()), Err(ConfigError::Syntax(_))),
            "{invalid}"
        );
    }
}

/// An invalid value is reported like any other problem, and the models
/// then load with the defaults (the GPU on).
#[test]
fn an_invalid_gpu_value_is_reported_at_startup() {
    let paths = temp_paths("gpu-invalid");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "gpu_enabled = \"off\"\n").expect("write");

    let loaded = load_or_create(&paths).expect("load");
    let Some(problem @ ConfigError::Syntax(_)) = &loaded.problem else {
        panic!("{:?}", loaded.problem);
    };
    assert!(problem.to_string().contains(KEY_GPU_ENABLED), "{problem}");
    assert!(loaded.config.models.gpu_enabled);
    cleanup(&paths);
}

#[test]
fn select_all_when_empty_is_off_by_default_and_can_be_turned_on() {
    assert!(!parse("", &paths()).expect("defaults").select_all_when_empty);
    let on = parse("select_all_when_empty = true", &paths()).expect("valid");
    assert!(on.select_all_when_empty);
    assert!(matches!(
        parse(r#"select_all_when_empty = "yes""#, &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

#[test]
fn a_new_file_documents_select_all_when_empty_as_off() {
    let text = default_text();
    assert!(text.contains("select_all_when_empty = false"), "{text}");
}

#[test]
fn save_select_all_keeps_the_rest_of_the_file() {
    let paths = temp_paths("select-all");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "# mine\nstrength = \"conservative\"\n").expect("write");
    save_select_all_when_empty(&paths, true).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(text.contains("# mine"));
    let config = parse(&text, &paths).expect("valid");
    assert!(config.select_all_when_empty);
    assert_eq!(config.strength, Strength::Conservative);
    cleanup(&paths);
}

#[test]
fn kana_style_is_on_when_the_key_is_absent_and_can_be_turned_off() {
    assert!(parse("", &paths()).expect("defaults").kana_style);
    let off = parse("kana_style = false", &paths()).expect("valid");
    assert!(!off.kana_style);
    assert!(matches!(
        parse(r#"kana_style = "no""#, &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

#[test]
fn a_new_file_documents_kana_style_as_on() {
    let text = default_text();
    assert!(text.contains("kana_style = true"), "{text}");
}

#[test]
fn save_kana_style_keeps_the_rest_of_the_file() {
    let paths = temp_paths("kana-style");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "# mine\nstrength = \"conservative\"\n").expect("write");
    save_kana_style(&paths, false).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(text.contains("# mine"));
    let config = parse(&text, &paths).expect("valid");
    assert!(!config.kana_style);
    assert_eq!(config.strength, Strength::Conservative);
    cleanup(&paths);
}

#[test]
fn record_edits_is_on_when_the_key_is_absent_and_can_be_turned_off() {
    assert!(parse("", &paths()).expect("defaults").record_edits);
    let off = parse("record_edits = false", &paths()).expect("valid");
    assert!(!off.record_edits);
    assert!(matches!(
        parse(r#"record_edits = "no""#, &paths()),
        Err(ConfigError::Syntax(_))
    ));
}

#[test]
fn feedback_is_off_when_the_key_is_absent_and_can_be_turned_on() {
    assert!(!parse("", &paths()).expect("defaults").feedback_enabled);
    let on = parse("feedback_enabled = true", &paths()).expect("valid");
    assert!(on.feedback_enabled);
    let off = parse("feedback_enabled = false", &paths()).expect("valid");
    assert!(!off.feedback_enabled);
}

#[test]
fn feedback_enabled_must_be_a_boolean() {
    for text in [r#"feedback_enabled = "yes""#, "feedback_enabled = 1"] {
        assert!(
            matches!(parse(text, &paths()), Err(ConfigError::Syntax(_))),
            "{text}"
        );
    }
}

/// A new file says nothing about recording: feedback is a developer option.
#[test]
fn a_new_file_does_not_mention_feedback_or_recording() {
    let text = default_text();
    for word in ["feedback", "record_edits", "記録"] {
        assert!(!text.contains(word), "{word} in:\n{text}");
    }
    let loaded = parse(&text, &paths()).expect("template");
    assert!(!loaded.feedback_enabled);
}

#[test]
fn an_unparsable_file_falls_back_to_feedback_off() {
    let paths = temp_paths("feedback-broken");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "feedback_enabled = true\nhotkey = \n").expect("write");
    let loaded = load_or_create(&paths).expect("load");
    assert!(matches!(loaded.problem, Some(ConfigError::Syntax(_))));
    assert!(!loaded.config.feedback_enabled);
    cleanup(&paths);
}

#[test]
fn saving_another_setting_keeps_feedback_enabled() {
    let paths = temp_paths("feedback-keep");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "feedback_enabled = true\n").expect("write");
    save_record_edits(&paths, false).expect("save");
    save_strength(&paths, Strength::Conservative).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    let config = parse(&text, &paths).expect("valid");
    assert!(config.feedback_enabled);
    assert!(!config.record_edits);
    cleanup(&paths);
}

#[test]
fn save_record_edits_round_trips_and_keeps_the_rest_of_the_file() {
    let paths = temp_paths("record-edits");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(&paths.config_file, "# mine\nstrength = \"conservative\"\n").expect("write");
    save_record_edits(&paths, false).expect("save off");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(text.contains("# mine"));
    let config = parse(&text, &paths).expect("valid");
    assert!(!config.record_edits);
    assert_eq!(config.strength, Strength::Conservative);
    save_record_edits(&paths, true).expect("save on");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(parse(&text, &paths).expect("valid").record_edits);
    cleanup(&paths);
}

#[test]
fn a_new_file_leaves_record_edits_to_its_default_of_checked() {
    let paths = temp_paths("record-new");
    let loaded = load_or_create(&paths).expect("load");
    assert!(loaded.created);
    assert!(loaded.config.record_edits);
    cleanup(&paths);
}

#[test]
fn an_unparsable_file_falls_back_to_recording_off() {
    let paths = temp_paths("record-broken");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    std::fs::write(
        &paths.config_file,
        "record_edits = true
hotkey = \n",
    )
    .expect("write");
    let loaded = load_or_create(&paths).expect("load");
    assert!(matches!(loaded.problem, Some(ConfigError::Syntax(_))));
    assert!(!loaded.config.record_edits);
    cleanup(&paths);
}

#[test]
fn save_record_edits_refuses_an_invalid_file_and_leaves_it_alone() {
    let paths = temp_paths("record-invalid");
    std::fs::create_dir_all(&paths.data_dir).expect("dir");
    let broken = "copy_timeout_ms = 1\n";
    std::fs::write(&paths.config_file, broken).expect("write");
    let error = save_record_edits(&paths, false).expect_err("refused");
    assert!(matches!(error, ConfigError::InvalidForSave));
    assert_eq!(
        error.to_string(),
        "config.toml に誤りがあるため、この設定は保存できません。"
    );
    assert_eq!(
        std::fs::read_to_string(&paths.config_file).expect("read"),
        broken
    );
    assert!(!paths.config_file.with_extension("toml.bak").exists());
    cleanup(&paths);
}

#[test]
fn save_record_edits_creates_a_missing_file() {
    let paths = temp_paths("record-missing");
    save_record_edits(&paths, false).expect("save");
    let text = std::fs::read_to_string(&paths.config_file).expect("read");
    assert!(!parse(&text, &paths).expect("valid").record_edits);
    cleanup(&paths);
}

/// Saves from the two windows at once must not drop each other's change.
#[test]
fn concurrent_saves_of_different_keys_all_survive() {
    let paths = temp_paths("concurrent");
    for _ in 0..20 {
        std::fs::create_dir_all(&paths.data_dir).expect("dir");
        std::fs::write(&paths.config_file, default_text()).expect("write");
        std::thread::scope(|scope| {
            scope.spawn(|| save_strength(&paths, Strength::Conservative).expect("strength"));
            scope.spawn(|| save_select_all_when_empty(&paths, true).expect("select all"));
            scope.spawn(|| save_record_edits(&paths, false).expect("record"));
            scope.spawn(|| save_hotkey(&paths, &hotkey("Cmd+Shift+J")).expect("hotkey"));
        });
        let text = std::fs::read_to_string(&paths.config_file).expect("read");
        let config = parse(&text, &paths).expect("valid");
        assert_eq!(config.strength, Strength::Conservative);
        assert!(config.select_all_when_empty);
        assert!(!config.record_edits);
        assert_eq!(config.hotkey, hotkey("Cmd+Shift+J"));
    }
    cleanup(&paths);
}
