//! `config.toml`: defaults, parsing, validation and the hotkey update.
//!
//! Parsing and validation are pure (`parse`, `with_hotkey`). File access is
//! limited to `load_or_create` and `save_hotkey`.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;

use crate::fsutil::{self, WriteError};
use crate::hotkey::{Hotkey, HotkeyError};
use crate::log;
use crate::paths::AppPaths;
use crate::platform::os::fs as os_fs;
use crate::platform::ChainCheck;
use crate::strength::{self, Strength};

mod gpu_fallback;
mod template;

pub use template::default_text;

/// The OS's default (macOS: `Ctrl+Option+X`).
pub const DEFAULT_HOTKEY: &str = crate::platform::os::hotkey::DEFAULT;
pub const DEFAULT_COPY_TIMEOUT_MS: u64 = 500;
/// Phase-2 testing on the real machine used 300 (the spike's own default was 150).
pub const DEFAULT_RESTORE_DELAY_MS: u64 = 300;
pub const DEFAULT_PASTE_DELAY_MS: u64 = 100;

const COPY_TIMEOUT_RANGE_MS: RangeInclusive<u64> = 50..=5_000;
const RESTORE_DELAY_RANGE_MS: RangeInclusive<u64> = 0..=5_000;
const PASTE_DELAY_RANGE_MS: RangeInclusive<u64> = 0..=5_000;

const KEY_HOTKEY: &str = "hotkey";
const KEY_COPY_TIMEOUT: &str = "copy_timeout_ms";
const KEY_RESTORE_DELAY: &str = "restore_delay_ms";
const KEY_PASTE_DELAY: &str = "paste_delay_ms";
const KEY_ZENZ_MODEL: &str = "zenz_model";
const KEY_Q_MODEL: &str = "q_model";
const KEY_SUDACHI_DICT: &str = "sudachi_dict";
const KEY_STAGE2_ENABLED: &str = "stage2_enabled";
const KEY_ROMAJI_ENABLED: &str = "romaji_enabled";
const KEY_GPU_ENABLED: &str = "gpu_enabled";
const KEY_SELECT_ALL_WHEN_EMPTY: &str = "select_all_when_empty";
const KEY_KANA_STYLE: &str = "kana_style";
const KEY_STRENGTH: &str = "strength";
const KEY_RECORD_EDITS: &str = "record_edits";

/// File names under `models_dir` (what the copy commands in TESTING.md create).
pub const DEFAULT_ZENZ_MODEL: &str = "zenz-v3.2-small-Q5_K_M.gguf";
pub const DEFAULT_Q_MODEL: &str = "nogoji-proofread-v1-Q8_0.gguf";
pub const DEFAULT_SUDACHI_DICT: &str = "system.dic";
/// v1 decision: stage 2 (method Q) is on by default.
pub const DEFAULT_STAGE2_ENABLED: bool = true;
/// Off by default: Cmd+A changes the user's selection.
pub const DEFAULT_SELECT_ALL_WHEN_EMPTY: bool = false;
/// 「この修正を記録する」 starts checked once feedback is enabled.
pub const DEFAULT_RECORD_EDITS: bool = true;
/// Recording hand fixes to feedback.jsonl is a developer option: off unless
/// config.toml says `feedback_enabled = true`. Not written to a new file.
pub const DEFAULT_FEEDBACK_ENABLED: bool = false;
/// The romaji stage is on by default (set in config.toml only).
pub const DEFAULT_ROMAJI_ENABLED: bool = true;
/// The models run on the GPU unless config.toml says `gpu_enabled = false`
/// (for a GPU driver that misbehaves). Set in config.toml only.
pub const DEFAULT_GPU_ENABLED: bool = true;
/// 「ひらがなで書くのがふつうの語を、ひらがなにする」 is on by default.
pub const DEFAULT_KANA_STYLE: bool = true;
/// 修正の強さ written to a new config.toml (= `Strength::default()`).
pub const DEFAULT_STRENGTH: &str = "strong";
const HOME: &str = "~";
const HOME_PREFIX: &str = "~/";
const BACKUP_EXTENSION: &str = "toml.bak";

/// One rewrite of config.toml at a time in this process: both windows save
/// through read-change-write, and two at once would drop one change (and
/// share the temp file).
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub hotkey: Hotkey,
    /// Upper bound for the selection to arrive after Cmd+C.
    pub copy_timeout: Duration,
    /// Wait between Cmd+V and putting the original clipboard back.
    pub restore_delay: Duration,
    /// Extra wait after the original app is frontmost again, before Cmd+V.
    pub paste_delay: Duration,
    pub models_dir: PathBuf,
    pub models: ModelSettings,
    /// 修正の強さ (stage 1 threshold).
    pub strength: Strength,
    /// With nothing selected, take the focused text field's whole text.
    pub select_all_when_empty: bool,
    /// Rewrite words normally written in hiragana (殆ど → ほとんど) as the
    /// last step of every proofread, whatever the strength.
    pub kana_style: bool,
    /// The editor's 「この修正を記録する」 checkbox, as last left.
    pub record_edits: bool,
    /// Hand fixes may be recorded at all (the checkbox, feedback.jsonl and
    /// 「記録を Finder で表示」). When false, nothing is ever recorded.
    pub feedback_enabled: bool,
}

/// The model files (resolved to full paths) and which stages run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSettings {
    pub zenz_model: PathBuf,
    pub q_model: PathBuf,
    pub sudachi_dict: PathBuf,
    pub stage2_enabled: bool,
    /// The romaji stage (typos left as Latin letters, e.g. `mール`).
    pub romaji_enabled: bool,
    /// False: both models load with no layer on the GPU (run on the CPU).
    pub gpu_enabled: bool,
}

/// The file as written by the user; every key is optional.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    hotkey: Option<String>,
    copy_timeout_ms: Option<u64>,
    restore_delay_ms: Option<u64>,
    paste_delay_ms: Option<u64>,
    models_dir: Option<String>,
    zenz_model: Option<String>,
    q_model: Option<String>,
    sudachi_dict: Option<String>,
    stage2_enabled: Option<bool>,
    romaji_enabled: Option<bool>,
    gpu_enabled: Option<bool>,
    strength: Option<String>,
    select_all_when_empty: Option<bool>,
    kana_style: Option<bool>,
    record_edits: Option<bool>,
    feedback_enabled: Option<bool>,
}

#[derive(Debug)]
pub enum ConfigError {
    /// Not valid TOML, a wrong type, or an unknown key.
    Syntax(String),
    Hotkey {
        value: String,
        reason: HotkeyError,
    },
    OutOfRange {
        key: &'static str,
        value: u64,
        range: RangeInclusive<u64>,
    },
    EmptyModelsDir,
    /// `strength` is not one of [`strength::ALLOWED`]; holds the value.
    Strength(String),
    /// A model file name is empty; holds the key.
    EmptyModelFile(&'static str),
    /// `models_dir` must be absolute or start with `~`.
    RelativeModelsDir(String),
    /// config.toml has an error, so a setting that must not reset the file
    /// (「この修正を記録する」) is not saved.
    InvalidForSave,
    /// config.toml is a symlink; it is not rewritten.
    Symlink(PathBuf),
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// How an absolute `models_dir` starts, as the message for a relative one
/// says it. `~` is taken on every OS (see `resolve_models_dir`).
#[cfg(any(target_os = "macos", test))]
const MACOS_ABSOLUTE_PATH: &str = "/ か ~ で始まるパス";
/// Only the `/` form: a `\` in a TOML string starts an escape, and the
/// template already says to write separators as `/`.
#[cfg(any(windows, test))]
const WINDOWS_ABSOLUTE_PATH: &str = "C:/ のようにドライブから始まるパス（または ~ で始まるパス）";

#[cfg(target_os = "macos")]
const THIS_OS_ABSOLUTE_PATH: &str = MACOS_ABSOLUTE_PATH;
#[cfg(windows)]
const THIS_OS_ABSOLUTE_PATH: &str = WINDOWS_ABSOLUTE_PATH;

fn relative_models_dir_message(value: &str, absolute_path: &str) -> String {
    format!("models_dir の値 \"{value}\" は相対パスです。{absolute_path}を指定してください。")
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax(detail) => write!(f, "設定ファイルの書式が正しくありません。\n{detail}"),
            Self::Hotkey { value, reason } => {
                write!(
                    f,
                    "{KEY_HOTKEY} の値 \"{value}\" が正しくありません。{reason}"
                )
            }
            Self::OutOfRange { key, value, range } => write!(
                f,
                "{key} の値 {value} が範囲外です。{} 以上 {} 以下で指定してください。",
                range.start(),
                range.end()
            ),
            Self::EmptyModelsDir => write!(f, "models_dir が空です。"),
            Self::EmptyModelFile(key) => write!(f, "{key} が空です。"),
            Self::Strength(value) => write!(
                f,
                "{KEY_STRENGTH} の値 \"{value}\" が正しくありません。{} のどちらかにしてください。",
                strength::ALLOWED.map(|name| format!("\"{name}\"")).join(" か ")
            ),
            Self::RelativeModelsDir(value) => {
                f.write_str(&relative_models_dir_message(value, THIS_OS_ABSOLUTE_PATH))
            }
            Self::InvalidForSave => write!(
                f,
                "config.toml に誤りがあるため、この設定は保存できません。"
            ),
            Self::Symlink(path) => write!(
                f,
                "{} はシンボリックリンクなので書き換えません。リンク先のファイルを直接編集してください。",
                path.display()
            ),
            Self::Read { path, source } => {
                write!(f, "{} を読めません。{source}", path.display())
            }
            Self::Write { path, source } => {
                write!(f, "{} に書き込めません。{source}", path.display())
            }
            Self::CreateDir { path, source } => {
                write!(f, "フォルダ {} を作れません。{source}", path.display())
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// Result of loading at startup. The app always gets a usable `config`;
/// `problem` says what must be reported to the user.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub problem: Option<ConfigError>,
    /// The file did not exist and was written with defaults.
    pub created: bool,
}

impl Config {
    /// Built from constants that the tests prove valid, so this cannot fail in
    /// practice; the error is still propagated instead of unwrapped.
    pub fn defaults(paths: &AppPaths) -> Result<Self, ConfigError> {
        parse("", paths)
    }
}

/// Parses and validates the text of config.toml. Missing keys get defaults.
pub fn parse(text: &str, paths: &AppPaths) -> Result<Config, ConfigError> {
    let raw: RawConfig =
        toml::from_str(text).map_err(|error| ConfigError::Syntax(error.to_string()))?;
    let hotkey_text = raw
        .hotkey
        .clone()
        .unwrap_or_else(|| DEFAULT_HOTKEY.to_owned());
    let hotkey = Hotkey::parse(&hotkey_text).map_err(|reason| ConfigError::Hotkey {
        value: hotkey_text,
        reason,
    })?;
    let models_dir = resolve_models_dir(raw.models_dir.as_deref(), paths)?;
    Ok(Config {
        hotkey,
        copy_timeout: millis_in_range(
            KEY_COPY_TIMEOUT,
            raw.copy_timeout_ms.unwrap_or(DEFAULT_COPY_TIMEOUT_MS),
            COPY_TIMEOUT_RANGE_MS,
        )?,
        restore_delay: millis_in_range(
            KEY_RESTORE_DELAY,
            raw.restore_delay_ms.unwrap_or(DEFAULT_RESTORE_DELAY_MS),
            RESTORE_DELAY_RANGE_MS,
        )?,
        paste_delay: millis_in_range(
            KEY_PASTE_DELAY,
            raw.paste_delay_ms.unwrap_or(DEFAULT_PASTE_DELAY_MS),
            PASTE_DELAY_RANGE_MS,
        )?,
        strength: resolve_strength(raw.strength.as_deref())?,
        select_all_when_empty: raw
            .select_all_when_empty
            .unwrap_or(DEFAULT_SELECT_ALL_WHEN_EMPTY),
        kana_style: raw.kana_style.unwrap_or(DEFAULT_KANA_STYLE),
        record_edits: raw.record_edits.unwrap_or(DEFAULT_RECORD_EDITS),
        feedback_enabled: raw.feedback_enabled.unwrap_or(DEFAULT_FEEDBACK_ENABLED),
        models: resolve_models(&raw, &models_dir, paths)?,
        models_dir,
    })
}

fn resolve_models(
    raw: &RawConfig,
    models_dir: &Path,
    paths: &AppPaths,
) -> Result<ModelSettings, ConfigError> {
    let file = |key: &'static str, value: &Option<String>, default: &str| {
        resolve_model_file(key, value.as_deref().unwrap_or(default), models_dir, paths)
    };
    Ok(ModelSettings {
        zenz_model: file(KEY_ZENZ_MODEL, &raw.zenz_model, DEFAULT_ZENZ_MODEL)?,
        q_model: file(KEY_Q_MODEL, &raw.q_model, DEFAULT_Q_MODEL)?,
        sudachi_dict: file(KEY_SUDACHI_DICT, &raw.sudachi_dict, DEFAULT_SUDACHI_DICT)?,
        stage2_enabled: raw.stage2_enabled.unwrap_or(DEFAULT_STAGE2_ENABLED),
        romaji_enabled: raw.romaji_enabled.unwrap_or(DEFAULT_ROMAJI_ENABLED),
        gpu_enabled: raw.gpu_enabled.unwrap_or(DEFAULT_GPU_ENABLED),
    })
}

/// An absolute path, `~/...`, or a name relative to `models_dir`.
fn resolve_model_file(
    key: &'static str,
    value: &str,
    models_dir: &Path,
    paths: &AppPaths,
) -> Result<PathBuf, ConfigError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(ConfigError::EmptyModelFile(key));
    }
    if let Some(rest) = value.strip_prefix(HOME_PREFIX) {
        return Ok(paths.home_dir.join(rest));
    }
    Ok(models_dir.join(value))
}

fn millis_in_range(
    key: &'static str,
    value: u64,
    range: RangeInclusive<u64>,
) -> Result<Duration, ConfigError> {
    if range.contains(&value) {
        Ok(Duration::from_millis(value))
    } else {
        Err(ConfigError::OutOfRange { key, value, range })
    }
}

/// Accepts an absolute path, `~` or `~/...`; falls back to the default when
/// the key is absent.
fn resolve_models_dir(value: Option<&str>, paths: &AppPaths) -> Result<PathBuf, ConfigError> {
    let Some(value) = value else {
        return Ok(paths.default_models_dir.clone());
    };
    let value = value.trim();
    if value.is_empty() {
        return Err(ConfigError::EmptyModelsDir);
    }
    if value == HOME {
        return Ok(paths.home_dir.clone());
    }
    if let Some(rest) = value.strip_prefix(HOME_PREFIX) {
        return Ok(paths.home_dir.join(rest));
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(ConfigError::RelativeModelsDir(value.to_owned()))
    }
}

/// Returns `text` with only the hotkey replaced; comments and the other keys
/// stay as the user wrote them.
pub fn with_hotkey(text: &str, hotkey: &Hotkey) -> Result<String, ConfigError> {
    with_value(text, KEY_HOTKEY, hotkey.canonical())
}

/// Sets one key, keeping comments and the other keys as written.
fn with_value(
    text: &str,
    key: &str,
    value: impl Into<toml_edit::Value>,
) -> Result<String, ConfigError> {
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error: toml_edit::TomlError| ConfigError::Syntax(error.to_string()))?;
    document[key] = toml_edit::value(value);
    Ok(document.to_string())
}

/// Loads config.toml, creating it (and the data and models folders) when
/// missing. Never fails: on any problem the defaults are used and the problem
/// is returned for display. An invalid file is left untouched.
pub fn load_or_create(paths: &AppPaths) -> Result<Loaded, ConfigError> {
    // Fail-safe: when the file cannot be used, hand corrections are not
    // recorded until the user checks the box (a new file still starts on).
    let defaults = Config {
        record_edits: false,
        ..Config::defaults(paths)?
    };
    let (config, problem, created) = match read_or_create(paths) {
        Ok((text, created)) => match parse(&text, paths) {
            Ok(config) => (config, None, created),
            Err(error) => (with_gpu_from_invalid(defaults, &text), Some(error), created),
        },
        Err(error) => (defaults, Some(error), false),
    };
    let problem = problem.or_else(|| create_models_dir(paths, &config.models_dir).err());
    Ok(Loaded {
        config,
        problem,
        created,
    })
}

/// The defaults for an invalid file, with the GPU kept off when the file
/// itself says `gpu_enabled = false` (see `gpu_fallback`).
fn with_gpu_from_invalid(defaults: Config, text: &str) -> Config {
    if !gpu_fallback::gpu_off_in_invalid_file(text) {
        return defaults;
    }
    Config {
        models: ModelSettings {
            gpu_enabled: false,
            ..defaults.models
        },
        ..defaults
    }
}

/// The fresh default file that replaces an invalid one, keeping
/// `gpu_enabled = false` when the invalid file said so.
fn reset_text(invalid: &str) -> Result<String, ConfigError> {
    let fresh = default_text();
    if gpu_fallback::gpu_off_in_invalid_file(invalid) {
        with_value(&fresh, KEY_GPU_ENABLED, false)
    } else {
        Ok(fresh)
    }
}

/// Returns the file's text and whether it was just created.
fn read_or_create(paths: &AppPaths) -> Result<(String, bool), ConfigError> {
    let path = &paths.config_file;
    // Also tightens a folder left by an older build.
    create_own_dir(&paths.data_dir)?;
    match std::fs::read_to_string(path) {
        Ok(text) => Ok((text, false)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let text = default_text();
            write_atomically(path, &text)?;
            Ok((text, true))
        }
        Err(source) => Err(ConfigError::Read {
            path: path.clone(),
            source,
        }),
    }
}

/// For `models_dir`, which may be the user's own folder: new folders are
/// `0700`, an existing one keeps its mode.
fn create_dir(path: &Path) -> Result<(), ConfigError> {
    fsutil::create_private_dir(path).map_err(|source| ConfigError::CreateDir {
        path: path.to_path_buf(),
        source,
    })
}

/// The default models folder is nogoji's own (`0700`); a folder the user
/// chose keeps its mode. When the default folder is not in the data folder
/// (Windows: `%LOCALAPPDATA%\nogoji\models`), its parent is nogoji's own
/// too and is made owner-only first. macOS: the parent is the data folder,
/// already handled.
fn create_models_dir(paths: &AppPaths, models_dir: &Path) -> Result<(), ConfigError> {
    if models_dir == paths.default_models_dir {
        if let Some(parent) = models_dir
            .parent()
            .filter(|parent| *parent != paths.data_dir)
        {
            create_own_dir(parent)?;
        }
        create_own_dir(models_dir)
    } else if is_missing(models_dir) {
        create_chosen_models_dir(models_dir)
    } else {
        create_dir(models_dir)
    }
}

/// Nothing at `path` itself (a symlink, even a dangling one, counts).
fn is_missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// A missing `models_dir` the user chose is made only where the download
/// and the load would accept it (Q133: `folder_chain`, which judges a
/// missing folder by the nearest one that exists). Elsewhere (a folder
/// others can replace, a drive that ignores owners, a sync root such as
/// OneDrive) nothing is made there; the download or the load then reports
/// the refusal. Not a startup problem: only the kind is logged.
fn create_chosen_models_dir(models_dir: &Path) -> Result<(), ConfigError> {
    let kind = match os_fs::folder_chain(models_dir) {
        Ok(ChainCheck::Kept) => return create_dir(models_dir),
        Ok(ChainCheck::Open(_)) => "others-can-replace",
        Ok(ChainCheck::NoOwners(_)) => "no-owners",
        Ok(ChainCheck::Synced(_)) => "synced",
        Err(error) => {
            // The kind only: the log names no path here.
            log::line(&format!(
                "config: models_dir not created; kind=check-failed error={}",
                error.kind()
            ));
            return Ok(());
        }
    };
    log::line(&format!("config: models_dir not created; kind={kind}"));
    Ok(())
}

/// nogoji's own data folder: always `0700`.
fn create_own_dir(path: &Path) -> Result<(), ConfigError> {
    fsutil::ensure_private_dir(path).map_err(|source| ConfigError::CreateDir {
        path: path.to_path_buf(),
        source,
    })
}

/// Writes the new hotkey to config.toml. If the current file is missing or
/// invalid, a fresh default file is written instead (an invalid one is first
/// copied to `config.toml.bak`).
pub fn save_hotkey(paths: &AppPaths, hotkey: &Hotkey) -> Result<(), ConfigError> {
    update_file(paths, WhenInvalid::BackUpAndReset, |text| {
        with_hotkey(text, hotkey)
    })
}

/// What `update_file` does with a config.toml that does not parse.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WhenInvalid {
    /// Copy it to `config.toml.bak` and change a fresh default file.
    BackUpAndReset,
    /// Leave it alone and return [`ConfigError::InvalidForSave`].
    Refuse,
}

/// Rewrites config.toml through `change`. A missing file is replaced by a
/// fresh default file; an invalid one is handled as `when_invalid` says.
fn update_file(
    paths: &AppPaths,
    when_invalid: WhenInvalid,
    change: impl FnOnce(&str) -> Result<String, ConfigError>,
) -> Result<(), ConfigError> {
    let _lock = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let path = &paths.config_file;
    let base = match read_existing(path)? {
        Some(text) if parse(&text, paths).is_ok() => text,
        Some(_) if when_invalid == WhenInvalid::Refuse => return Err(ConfigError::InvalidForSave),
        Some(invalid) => {
            write_atomically(&path.with_extension(BACKUP_EXTENSION), &invalid)?;
            reset_text(&invalid)?
        }
        None => default_text(),
    };
    create_own_dir(&paths.data_dir)?;
    write_atomically(path, &change(&base)?)
}

/// The file's text, or `None` if it does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Writes the select-all option to config.toml (like [`save_hotkey`]).
pub fn save_select_all_when_empty(paths: &AppPaths, enabled: bool) -> Result<(), ConfigError> {
    update_file(paths, WhenInvalid::BackUpAndReset, |text| {
        with_value(text, KEY_SELECT_ALL_WHEN_EMPTY, enabled)
    })
}

/// Writes the kana-style option to config.toml (like [`save_hotkey`]).
pub fn save_kana_style(paths: &AppPaths, enabled: bool) -> Result<(), ConfigError> {
    update_file(paths, WhenInvalid::BackUpAndReset, |text| {
        with_value(text, KEY_KANA_STYLE, enabled)
    })
}

/// Writes the 「この修正を記録する」 state to config.toml. Unlike the other
/// settings, an invalid file is refused rather than reset.
pub fn save_record_edits(paths: &AppPaths, enabled: bool) -> Result<(), ConfigError> {
    update_file(paths, WhenInvalid::Refuse, |text| {
        with_value(text, KEY_RECORD_EDITS, enabled)
    })
}

/// Returns `text` with only `strength` replaced (or added).
pub fn with_strength(text: &str, strength: Strength) -> Result<String, ConfigError> {
    with_value(text, KEY_STRENGTH, strength.as_str())
}

/// Writes the new strength to config.toml (like [`save_hotkey`]).
pub fn save_strength(paths: &AppPaths, strength: Strength) -> Result<(), ConfigError> {
    update_file(paths, WhenInvalid::BackUpAndReset, |text| {
        with_strength(text, strength)
    })
}

fn resolve_strength(value: Option<&str>) -> Result<Strength, ConfigError> {
    match value {
        None => Ok(Strength::default()),
        Some(text) => Strength::parse(text).ok_or_else(|| ConfigError::Strength(text.to_owned())),
    }
}

/// Private temp file + rename (see `fsutil`); a symlinked target is refused.
fn write_atomically(path: &Path, text: &str) -> Result<(), ConfigError> {
    fsutil::write_private_atomically(path, text.as_bytes()).map_err(|error| match error {
        WriteError::Symlink(path) => ConfigError::Symlink(path),
        WriteError::Io { path, source } => ConfigError::Write { path, source },
        // Not produced by the atomic write (it replaces the target), but
        // reported plainly if it ever is.
        other @ (WriteError::NotRegularFile(_) | WriteError::Changed(_)) => ConfigError::Write {
            path: path.to_path_buf(),
            source: std::io::Error::other(other.to_string()),
        },
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod relative_models_dir_tests {
    use super::*;

    #[test]
    fn the_macos_message_names_slash_and_tilde() {
        assert_eq!(
            relative_models_dir_message("models", MACOS_ABSOLUTE_PATH),
            "models_dir の値 \"models\" は相対パスです。/ か ~ で始まるパスを指定してください。"
        );
    }

    #[test]
    fn the_windows_message_names_a_drive_with_slashes_and_tilde() {
        let message = relative_models_dir_message("models", WINDOWS_ABSOLUTE_PATH);
        assert_eq!(
            message,
            "models_dir の値 \"models\" は相対パスです。\
             C:/ のようにドライブから始まるパス（または ~ で始まるパス）を指定してください。"
        );
        // No backslash: in config.toml it would start an escape.
        assert!(!message.contains('\\'), "{message}");
    }

    #[test]
    fn the_shown_message_uses_this_os_words() {
        let error = ConfigError::RelativeModelsDir("models".to_owned());
        assert_eq!(
            error.to_string(),
            relative_models_dir_message("models", THIS_OS_ABSOLUTE_PATH)
        );
    }
}
