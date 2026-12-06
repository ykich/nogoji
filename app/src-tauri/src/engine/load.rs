//! Loading the backend: the models from config.toml (or the demo
//! transform), and the Japanese message when that fails.

use std::path::{Path, PathBuf};
use std::time::Instant;

use nogoji_model::romaji::RomajiSettings;
use nogoji_model::{Proofreader, ProofreaderConfig};

use super::model_folders::{self, Chain};
use super::{Backend, LoadSpec};
use crate::config::ModelSettings;
use crate::engine_state::{self, NextStep, RequiredFile};
use crate::log;
use crate::platform::os::fs as os_fs;
use crate::romaji_log;
use crate::transform;

const WHAT_ZENZ: &str = "zenz のモデル（zenz_model）";
const WHAT_Q: &str = "方式Q のモデル（q_model）";
const WHAT_DICT: &str = "Sudachi の辞書（sudachi_dict）";

/// The files from config.toml, plus the stages and the strength to load with.
fn proofreader_config(spec: &LoadSpec) -> ProofreaderConfig {
    let models = &spec.models;
    let mut config = if models.stage2_enabled {
        ProofreaderConfig::new(&models.zenz_model, &models.q_model, &models.sudachi_dict)
    } else {
        // Stage 1 only: the Q model is not read (and need not exist).
        ProofreaderConfig::stage1_only(&models.zenz_model, &models.sudachi_dict)
    };
    config.romaji = RomajiSettings {
        enabled: models.romaji_enabled,
    };
    match spec.strength.stage1_settings() {
        Ok(settings) => config.stage1 = settings,
        Err(_invalid) => log::line("engine: invalid stage-1 settings; loading with the default"),
    }
    config
}

pub(super) fn load_backend(spec: &LoadSpec) -> Result<Backend, String> {
    if spec.demo {
        let delay =
            transform::dummy_delay(std::env::var(transform::DUMMY_DELAY_ENV).ok().as_deref());
        log::line(&format!(
            "engine: demo transform, delay_ms={}",
            delay.as_millis()
        ));
        return Ok(Backend::Demo(delay));
    }
    let config = proofreader_config(spec);
    load_models(spec, &config, &os_fs::file_chain)
}

/// The check of the model files and their folders (Q133), then the
/// models. `chain` is `os::fs::file_chain` in the app.
fn load_models(
    spec: &LoadSpec,
    config: &ProofreaderConfig,
    chain: &Chain<'_>,
) -> Result<Backend, String> {
    let models = &spec.models;
    if let Err(reason) = model_folders::check(config, chain) {
        return Err(failure_message(
            &reason,
            models,
            &spec.config_file,
            NextStep::AsTheReasonSays,
        ));
    }
    let started = Instant::now();
    match Proofreader::load(config) {
        Ok(proofreader) => {
            let timings = proofreader.load_timings();
            log::line(&format!(
                "engine: models ready load_ms={} dictionary_ms={:.0} zenz_ms={:.0} q_ms={:.0} split_kanji_index={} split_kanji_index_ms={:.0} warmup_ms={:.0} stage2_enabled={} romaji={} romaji_judge={} strength={} stage1_threshold={}",
                started.elapsed().as_millis(),
                timings.dictionary_ms,
                timings.zenz_ms,
                timings.q_ms,
                proofreader.split_kanji_index().as_str(),
                timings.split_kanji_index_ms,
                timings.warmup_ms,
                models.stage2_enabled,
                proofreader.romaji_settings().enabled,
                romaji_log::judge_status_name(proofreader.romaji_judge()),
                spec.strength.as_str(),
                proofreader.stage1_settings().threshold()
            ));
            if let Some(line) = romaji_log::judge_disabled_line(proofreader.romaji_judge()) {
                log::line(&line);
            }
            Ok(Backend::Model(Box::new(proofreader)))
        }
        Err(error) => {
            log::line(&format!("engine: load failed: {error}"));
            Err(failure_message(
                &engine_state::load_reason(&error),
                models,
                &spec.config_file,
                NextStep::PlaceFiles,
            ))
        }
    }
}

/// Whether the loaded models run on the CPU because llama.cpp sees no GPU.
/// Windows only (Q129: say that a correction takes seconds). macOS always
/// has Metal; it is not asked there, so its log stays as it was.
pub(super) fn runs_on_cpu_only() -> bool {
    if !cfg!(windows) {
        return false;
    }
    match nogoji_model::gpu_found() {
        Ok(found) => {
            log::line(&format!("engine: gpu_found={found}"));
            !found
        }
        Err(error) => {
            log::line(&format!("engine: gpu check failed: {error}"));
            false
        }
    }
}

fn failure_message(
    reason: &str,
    models: &ModelSettings,
    config_file: &Path,
    next: NextStep,
) -> String {
    let file = |what, path: &PathBuf| (what, path.clone());
    let mut wanted = vec![
        file(WHAT_ZENZ, &models.zenz_model),
        file(WHAT_DICT, &models.sudachi_dict),
    ];
    if models.stage2_enabled {
        wanted.insert(1, file(WHAT_Q, &models.q_model));
    }
    let files: Vec<RequiredFile<'_>> = wanted
        .iter()
        .map(|(what, path)| RequiredFile {
            what,
            path,
            exists: path.is_file(),
        })
        .collect();
    engine_state::load_failure_message(reason, &files, config_file, next)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::test_dir::Scratch;
    use super::*;
    use crate::platform::ChainCheck;
    use crate::strength::Strength;

    /// Model files in `models` (none of them there).
    fn spec(models: &Path) -> LoadSpec {
        LoadSpec {
            models: ModelSettings {
                zenz_model: models.join("zenz.gguf"),
                q_model: models.join("q.gguf"),
                sudachi_dict: models.join("system.dic"),
                stage2_enabled: true,
                romaji_enabled: false,
            },
            strength: Strength::Strong,
            config_file: models.join("config.toml"),
            user_words_file: models.join("words.txt"),
            demo: false,
        }
    }

    fn failure(result: Result<Backend, String>) -> String {
        match result {
            Ok(_) => panic!("loaded"),
            Err(message) => message,
        }
    }

    /// The refusal reaches the worker's failure message (the notice and the
    /// window's "unavailable" text), before any model file is opened: the
    /// files are missing, yet the message is not about a missing file, and
    /// it does not ask to put the files in place.
    #[test]
    fn a_refused_file_or_folder_fails_the_load_before_the_models_are_opened() {
        let dir = Scratch::new("load-refused");
        let spec = spec(&dir.0);
        let refuse = |path: &Path| -> std::io::Result<ChainCheck> {
            Ok(ChainCheck::Open(path.to_path_buf()))
        };
        let message = failure(load_models(&spec, &proofreader_config(&spec), &refuse));
        assert!(
            message.contains(model_folders::REASON_REPLACEABLE),
            "{message}"
        );
        assert!(!message.contains("見つかりません"), "{message}");
        assert!(!message.contains("ファイルを置くか"), "{message}");
        let restart = format!(
            "直したら、nogoji を起動し直してください（設定ファイル: {}）。",
            spec.config_file.display()
        );
        assert!(message.ends_with(&restart), "{message}");
    }

    /// The same through the real check: the models folder is private, but
    /// the folder above it lets others in.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_above_others_can_write_to_fails_the_real_load() {
        use std::os::unix::fs::PermissionsExt;

        let dir = Scratch::new("load-real");
        let above = dir.0.join("shared");
        let models = above.join("models");
        std::fs::create_dir_all(&models).expect("mkdir");
        std::fs::set_permissions(&models, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        std::fs::set_permissions(&above, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let message = failure(load_backend(&spec(&models)));
        assert!(
            message.contains(model_folders::REASON_REPLACEABLE),
            "{message}"
        );

        // Closed again, the load goes on and finds the files missing.
        std::fs::set_permissions(&above, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let message = failure(load_backend(&spec(&models)));
        assert!(
            !message.contains(model_folders::REASON_REPLACEABLE),
            "{message}"
        );
        assert!(message.contains("見つかりません"), "{message}");

        // A model file others may write to stops it again.
        let zenz = models.join("zenz.gguf");
        std::fs::write(&zenz, b"x").expect("write");
        std::fs::set_permissions(&zenz, std::fs::Permissions::from_mode(0o666)).expect("chmod");
        let message = failure(load_backend(&spec(&models)));
        assert!(
            message.contains(model_folders::REASON_REPLACEABLE),
            "{message}"
        );
    }
}
