//! Which files the first-run download may fetch, and what startup does.
//! Pure: paths and flags in, decisions out.

use std::path::{Path, PathBuf};

use crate::config::{ModelSettings, DEFAULT_Q_MODEL, DEFAULT_SUDACHI_DICT, DEFAULT_ZENZ_MODEL};
use crate::download::assets::AssetId;
use crate::download::plan::{self, Plan, Target};

/// `resolved` (the path the engine loads) if it is nogoji's own default
/// place for this file; `None` when config.toml points it elsewhere.
///
/// Decided by value, not by whether a key is present: the config.toml that
/// nogoji writes lists every file key with its default name. An explicit
/// `models_dir` other than the default folder therefore makes every file
/// `None` (never downloaded), and so does a file key with another name or
/// an absolute path elsewhere.
pub fn download_dest(
    resolved: &Path,
    default_models_dir: &Path,
    file_name: &str,
) -> Option<PathBuf> {
    (resolved == default_models_dir.join(file_name)).then(|| resolved.to_path_buf())
}

/// The app's three files with their destinations. The Q model is left out
/// (`None`) when stage 2 is off: the engine does not read it then.
pub fn download_targets(models: &ModelSettings, default_models_dir: &Path) -> Vec<Target> {
    let dest = |resolved: &PathBuf, name| download_dest(resolved, default_models_dir, name);
    let q_model = models
        .stage2_enabled
        .then(|| dest(&models.q_model, DEFAULT_Q_MODEL))
        .flatten();
    plan::app_targets(
        dest(&models.zenz_model, DEFAULT_ZENZ_MODEL),
        q_model,
        dest(&models.sudachi_dict, DEFAULT_SUDACHI_DICT),
    )
}

/// Whether the first-run window opens by itself at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoOpen {
    Yes,
    /// `NOGOJI_NO_DIALOGS` is set (automated checks).
    DialogsOff,
    /// config.toml could not be used: its dialog is up already, and the
    /// paths the download would use may not be the ones meant.
    ConfigProblem,
}

/// What setup does with the model worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    /// Start it now (every file is in place, or the demo transform needs none).
    StartEngine,
    /// Keep it for after the download.
    WaitForDownload { open: AutoOpen },
}

/// The facts setup decides from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StartupFacts {
    pub demo: bool,
    pub nothing_to_fetch: bool,
    pub dialogs_off: bool,
    pub config_problem: bool,
}

pub fn at_startup(facts: StartupFacts) -> Startup {
    if facts.demo || facts.nothing_to_fetch {
        return Startup::StartEngine;
    }
    let open = if facts.dialogs_off {
        AutoOpen::DialogsOff
    } else if facts.config_problem {
        AutoOpen::ConfigProblem
    } else {
        AutoOpen::Yes
    };
    Startup::WaitForDownload { open }
}

/// The planned files that would replace a regular file already there (of
/// the wrong size, or the plan would not list it). A missing path replaces
/// nothing; a symlink or a folder is refused by the job, not replaced.
pub fn replaced(plan: &Plan) -> Vec<AssetId> {
    plan.needed()
        .iter()
        .filter(|item| {
            std::fs::symlink_metadata(&item.dest).is_ok_and(|meta| meta.file_type().is_file())
        })
        .map(|item| item.asset.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::paths::{absolute_for_test, AppPaths};

    fn paths() -> AppPaths {
        AppPaths::in_data_dir(
            Path::new(&absolute_for_test("d/nogoji")),
            Path::new("/Users/u"),
        )
    }

    fn models(text: &str) -> ModelSettings {
        config::parse(text, &paths()).expect("valid config").models
    }

    fn dests(text: &str) -> Vec<(AssetId, Option<PathBuf>)> {
        download_targets(&models(text), &paths().default_models_dir)
            .into_iter()
            .map(|target| (target.asset.id, target.dest))
            .collect()
    }

    fn in_models(name: &str) -> Option<PathBuf> {
        Some(PathBuf::from(absolute_for_test("d/nogoji/models")).join(name))
    }

    /// The file nogoji writes on first launch names all three files: they
    /// must still be downloaded.
    #[test]
    fn the_default_config_file_downloads_all_three_into_the_models_folder() {
        assert_eq!(
            dests(&config::default_text()),
            vec![
                (AssetId::Zenz, in_models(DEFAULT_ZENZ_MODEL)),
                (AssetId::Proofread, in_models(DEFAULT_Q_MODEL)),
                (AssetId::SudachiDict, in_models(DEFAULT_SUDACHI_DICT)),
            ]
        );
        assert_eq!(dests(""), dests(&config::default_text()));
    }

    #[test]
    fn an_explicit_models_dir_means_nothing_is_downloaded() {
        let elsewhere = format!("models_dir = \"{}\"", absolute_for_test("elsewhere"));
        for text in [elsewhere.as_str(), "models_dir = \"~/models\""] {
            assert!(dests(text).iter().all(|(_, dest)| dest.is_none()), "{text}");
        }
    }

    #[test]
    fn models_dir_set_to_the_default_folder_is_not_an_override() {
        let text = format!("models_dir = \"{}\"", absolute_for_test("d/nogoji/models"));
        assert_eq!(dests(&text), dests(&config::default_text()));
    }

    /// With the models root apart from the data root (Windows:
    /// `%LOCALAPPDATA%` and `%APPDATA%`), naming the default models folder
    /// is still not an override.
    #[test]
    fn the_default_folder_under_its_own_root_is_not_an_override() {
        let paths = AppPaths::new(
            Path::new(&absolute_for_test("Roaming")),
            Path::new(&absolute_for_test("Local")),
            Path::new("/Users/u"),
        );
        let dests = |text: &str| {
            let models = config::parse(text, &paths).expect("valid").models;
            download_targets(&models, &paths.default_models_dir)
                .into_iter()
                .map(|target| target.dest)
                .collect::<Vec<_>>()
        };
        // A TOML literal string: a Windows path keeps its `\` as is.
        let text = format!("models_dir = '{}'", paths.default_models_dir.display());
        assert_eq!(dests(&text), dests(""));
        assert!(dests("").iter().all(Option::is_some), "{text}");
    }

    #[test]
    fn a_file_key_with_another_name_or_place_is_not_downloaded() {
        let found = dests("zenz_model = \"my-zenz.gguf\"\nsudachi_dict = \"/opt/dict/system.dic\"");
        assert_eq!(
            found,
            vec![
                (AssetId::Zenz, None),
                (AssetId::Proofread, in_models(DEFAULT_Q_MODEL)),
                (AssetId::SudachiDict, None),
            ]
        );
    }

    #[test]
    fn an_absolute_path_to_the_default_place_still_counts_as_the_default() {
        let found = dests(&format!(
            "q_model = \"{}\"",
            absolute_for_test("d/nogoji/models/nogoji-proofread-v1-Q8_0.gguf")
        ));
        assert_eq!(found[1], (AssetId::Proofread, in_models(DEFAULT_Q_MODEL)));
    }

    #[test]
    fn with_stage_2_off_the_q_model_is_not_downloaded() {
        let found = dests("stage2_enabled = false");
        assert_eq!(found[1], (AssetId::Proofread, None));
        assert!(found[0].1.is_some() && found[2].1.is_some());
    }

    fn facts(nothing_to_fetch: bool) -> StartupFacts {
        StartupFacts {
            nothing_to_fetch,
            ..StartupFacts::default()
        }
    }

    #[test]
    fn startup_waits_for_the_download_only_when_something_is_missing() {
        assert_eq!(at_startup(facts(true)), Startup::StartEngine);
        assert_eq!(
            at_startup(facts(false)),
            Startup::WaitForDownload {
                open: AutoOpen::Yes
            }
        );
    }

    #[test]
    fn the_demo_transform_never_waits_for_files() {
        let demo = StartupFacts {
            demo: true,
            ..facts(false)
        };
        assert_eq!(at_startup(demo), Startup::StartEngine);
    }

    #[test]
    fn with_dialogs_off_the_window_is_not_opened_by_itself() {
        let off = StartupFacts {
            dialogs_off: true,
            config_problem: true,
            ..facts(false)
        };
        assert_eq!(
            at_startup(off),
            Startup::WaitForDownload {
                open: AutoOpen::DialogsOff
            }
        );
    }

    #[test]
    fn with_a_broken_config_file_the_window_is_not_opened_by_itself() {
        let broken = StartupFacts {
            config_problem: true,
            ..facts(false)
        };
        assert_eq!(
            at_startup(broken),
            Startup::WaitForDownload {
                open: AutoOpen::ConfigProblem
            }
        );
    }

    /// A temporary folder of its own under the system temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("nogoji-onboarding-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // Best effort: a leftover temp folder is harmless.
            let _ignored = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_a_regular_file_of_the_wrong_size_counts_as_replaced() {
        let scratch = Scratch::new("replaced");
        let dir = &scratch.0;
        // Wrong size: replaced. Missing: not replaced. A folder: refused, not replaced.
        std::fs::write(dir.join(DEFAULT_ZENZ_MODEL), b"short").expect("write");
        std::fs::create_dir(dir.join(DEFAULT_SUDACHI_DICT)).expect("mkdir");
        let targets = plan::app_targets(
            Some(dir.join(DEFAULT_ZENZ_MODEL)),
            Some(dir.join(DEFAULT_Q_MODEL)),
            Some(dir.join(DEFAULT_SUDACHI_DICT)),
        );
        assert_eq!(replaced(&plan::plan(&targets)), vec![AssetId::Zenz]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_counted_as_replaced() {
        let scratch = Scratch::new("symlink");
        let dir = &scratch.0;
        let elsewhere = dir.join("elsewhere.gguf");
        std::fs::write(&elsewhere, b"short").expect("write");
        std::os::unix::fs::symlink(&elsewhere, dir.join(DEFAULT_ZENZ_MODEL)).expect("symlink");
        let targets = plan::app_targets(Some(dir.join(DEFAULT_ZENZ_MODEL)), None, None);
        assert_eq!(replaced(&plan::plan(&targets)), Vec::<AssetId>::new());
    }

    /// Windows: a file symlink needs Developer Mode; without it there is
    /// nothing to show here.
    #[cfg(windows)]
    #[test]
    fn a_symlink_is_not_counted_as_replaced() {
        use crate::platform::os::fs::testing::symlink_file;
        let scratch = Scratch::new("win-symlink");
        let dir = &scratch.0;
        let elsewhere = dir.join("elsewhere.gguf");
        std::fs::write(&elsewhere, b"short").expect("write");
        if !symlink_file(&dir.join(DEFAULT_ZENZ_MODEL), &elsewhere) {
            return;
        }
        let targets = plan::app_targets(Some(dir.join(DEFAULT_ZENZ_MODEL)), None, None);
        assert_eq!(replaced(&plan::plan(&targets)), Vec::<AssetId>::new());
    }
}
