//! Where nogoji keeps its files. Pure path arithmetic; nothing is created here.

use std::path::{Path, PathBuf};

use crate::user_words;

/// Directory name under `~/Library/Application Support/` (Windows: under
/// `%APPDATA%`, and under `%LOCALAPPDATA%` for the models). Fixed by the
/// project, so it is not derived from the bundle identifier.
pub const APP_DIR_NAME: &str = "nogoji";
const CONFIG_FILE_NAME: &str = "config.toml";
const MODELS_DIR_NAME: &str = "models";
const WINDOW_STATE_FILE_NAME: &str = "window-state.json";
/// Environment variable naming another data folder (absolute path). For
/// trying nogoji without touching the real config, e.g. in a launch check.
pub const DATA_DIR_ENV: &str = "NOGOJI_DATA_DIR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// `~/Library/Application Support/nogoji` (Windows:
    /// `%APPDATA%\nogoji`)
    pub data_dir: PathBuf,
    pub config_file: PathBuf,
    /// Used when config.toml does not set `models_dir`. `<data_dir>/models`,
    /// except on Windows: `%LOCALAPPDATA%\nogoji\models`, so that several
    /// GB never roam with the profile.
    pub default_models_dir: PathBuf,
    pub window_state_file: PathBuf,
    /// The user dictionary (`words.txt`, see `user_words`).
    pub user_words_file: PathBuf,
    pub home_dir: PathBuf,
}

impl AppPaths {
    /// `data_root` is the per-user data directory
    /// (`~/Library/Application Support` on macOS, the roaming `%APPDATA%`
    /// on Windows). `local_root` is the one that stays on this computer
    /// (Windows: `%LOCALAPPDATA%`); only Windows uses it, for the models.
    pub fn new(data_root: &Path, local_root: &Path, home_dir: &Path) -> Self {
        let models_root = models_root(data_root, local_root);
        Self {
            default_models_dir: models_root.join(APP_DIR_NAME).join(MODELS_DIR_NAME),
            ..Self::in_data_dir(&data_root.join(APP_DIR_NAME), home_dir)
        }
    }

    /// Every file directly under `data_dir`.
    pub fn in_data_dir(data_dir: &Path, home_dir: &Path) -> Self {
        let data_dir = data_dir.to_path_buf();
        Self {
            config_file: data_dir.join(CONFIG_FILE_NAME),
            default_models_dir: data_dir.join(MODELS_DIR_NAME),
            window_state_file: data_dir.join(WINDOW_STATE_FILE_NAME),
            user_words_file: data_dir.join(user_words::FILE_NAME),
            data_dir,
            home_dir: home_dir.to_path_buf(),
        }
    }
}

/// The root the default models folder goes under: the data root.
#[cfg(not(windows))]
fn models_root<'a>(data_root: &'a Path, _local_root: &'a Path) -> &'a Path {
    data_root
}

/// The root the default models folder goes under: the local one, so the
/// models never roam with the profile.
#[cfg(windows)]
fn models_root<'a>(_data_root: &'a Path, local_root: &'a Path) -> &'a Path {
    local_root
}

/// The value of [`DATA_DIR_ENV`] if it is a usable absolute path.
pub fn data_dir_override(value: Option<&str>) -> Option<PathBuf> {
    let value = value?.trim();
    let path = PathBuf::from(value);
    (!value.is_empty() && path.is_absolute()).then_some(path)
}

/// Where [`absolute_for_test`] starts: on Windows a path is absolute only
/// with a drive.
#[cfg(all(test, windows))]
const TEST_ROOT: &str = "C:/";
#[cfg(all(test, not(windows)))]
const TEST_ROOT: &str = "/";

/// A made-up absolute path for tests: `/<rest>` on macOS, `C:/<rest>` on
/// Windows. Forward slashes only, so it goes into a TOML string as is.
#[cfg(test)]
pub fn absolute_for_test(rest: &str) -> String {
    format!("{TEST_ROOT}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_override_accepts_only_absolute_paths() {
        let absolute = absolute_for_test("tmp/nogoji-test");
        assert_eq!(
            data_dir_override(Some(&absolute)),
            Some(PathBuf::from(&absolute))
        );
        assert_eq!(data_dir_override(Some("relative/dir")), None);
        assert_eq!(data_dir_override(Some("  ")), None);
        assert_eq!(data_dir_override(None), None);
    }

    #[test]
    fn an_overridden_data_dir_holds_every_file() {
        let paths = AppPaths::in_data_dir(Path::new("/tmp/n"), Path::new("/Users/u"));
        assert_eq!(paths.data_dir, Path::new("/tmp/n"));
        assert_eq!(paths.config_file, Path::new("/tmp/n/config.toml"));
        assert_eq!(paths.default_models_dir, Path::new("/tmp/n/models"));
        assert_eq!(
            paths.window_state_file,
            Path::new("/tmp/n/window-state.json")
        );
        assert_eq!(paths.user_words_file, Path::new("/tmp/n/words.txt"));
    }

    #[test]
    fn files_live_under_the_nogoji_directory() {
        let paths = AppPaths::new(
            Path::new("/Users/u/Library/Application Support"),
            Path::new("/Users/u/Library/Application Support"),
            Path::new("/Users/u"),
        );
        let base = Path::new("/Users/u/Library/Application Support/nogoji");
        assert_eq!(paths.data_dir, base);
        assert_eq!(paths.config_file, base.join("config.toml"));
        assert_eq!(paths.default_models_dir, base.join("models"));
        assert_eq!(paths.window_state_file, base.join("window-state.json"));
        assert_eq!(paths.home_dir, Path::new("/Users/u"));
    }

    /// Made-up roots that differ, as `%APPDATA%` and `%LOCALAPPDATA%` do.
    fn two_roots() -> AppPaths {
        AppPaths::new(
            Path::new("/u/Roaming"),
            Path::new("/u/Local"),
            Path::new("/u"),
        )
    }

    #[cfg(not(windows))]
    #[test]
    fn the_models_stay_in_the_data_folder() {
        let paths = two_roots();
        assert_eq!(
            paths.default_models_dir,
            Path::new("/u/Roaming/nogoji/models")
        );
        assert_eq!(
            paths.config_file,
            Path::new("/u/Roaming/nogoji/config.toml")
        );
    }

    /// Windows: only the models go to the local root; the rest roams.
    #[cfg(windows)]
    #[test]
    fn the_models_go_to_the_local_root_and_the_rest_roams() {
        let paths = two_roots();
        assert_eq!(
            paths.default_models_dir,
            Path::new("/u/Local/nogoji/models")
        );
        assert_eq!(paths.data_dir, Path::new("/u/Roaming/nogoji"));
        assert_eq!(
            paths.config_file,
            Path::new("/u/Roaming/nogoji/config.toml")
        );
        assert_eq!(
            paths.user_words_file,
            Path::new("/u/Roaming/nogoji/words.txt")
        );
        assert_eq!(
            paths.window_state_file,
            Path::new("/u/Roaming/nogoji/window-state.json")
        );
    }
}
