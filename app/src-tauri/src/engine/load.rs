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
    // `gpu_enabled = false`: no layer on the GPU for either model.
    config.zenz.gpu = models.gpu_enabled;
    config.q.gpu = models.gpu_enabled;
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
    if !models.gpu_enabled {
        // Before the load: a broken GPU driver may end the process inside it.
        log::line("engine: gpu off by config (gpu_enabled=false); loading the models on the CPU");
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

/// Whether the loaded models run on the CPU, and why (Q129: the windows
/// then say that a correction takes seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuOnly {
    /// On the GPU, or not known (nothing loaded, or not asked: macOS).
    No,
    /// llama.cpp sees no GPU (Windows only).
    NoGpuFound,
    /// config.toml says `gpu_enabled = false` (any OS).
    GpuOffInConfig,
}

impl CpuOnly {
    /// For the windows: the models run on the CPU (whatever the reason).
    pub fn runs_on_cpu(self) -> bool {
        self != Self::No
    }

    /// For the windows: the CPU because config.toml turned the GPU off.
    pub fn gpu_off_in_config(self) -> bool {
        self == Self::GpuOffInConfig
    }
}

/// For loaded models. The key wins and llama.cpp is not asked then; with
/// the key on, as before (asked on Windows only).
pub(super) fn cpu_only(gpu_enabled: bool) -> CpuOnly {
    if !gpu_enabled {
        return CpuOnly::GpuOffInConfig;
    }
    if runs_on_cpu_only() {
        CpuOnly::NoGpuFound
    } else {
        CpuOnly::No
    }
}

/// Whether the loaded models run on the CPU because llama.cpp sees no GPU.
/// Windows only (Q129: say that a correction takes seconds). macOS always
/// has Metal; it is not asked there, so its log stays as it was.
fn runs_on_cpu_only() -> bool {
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
                gpu_enabled: true,
            },
            strength: Strength::Strong,
            config_file: models.join("config.toml"),
            user_words_file: models.join("words.txt"),
            demo: false,
        }
    }

    /// `gpu_enabled = false` asks both models for zero GPU layers, with
    /// stage 2 on or off; the default keeps both on the GPU.
    #[test]
    fn the_gpu_key_reaches_both_models() {
        let dir = Path::new("/nonexistent");
        for stage2_enabled in [true, false] {
            for gpu_enabled in [true, false] {
                let base = spec(dir);
                let spec = LoadSpec {
                    models: ModelSettings {
                        stage2_enabled,
                        gpu_enabled,
                        ..base.models
                    },
                    ..base
                };
                let config = proofreader_config(&spec);
                assert_eq!(config.zenz.gpu, gpu_enabled, "stage2={stage2_enabled}");
                assert_eq!(config.q.gpu, gpu_enabled, "stage2={stage2_enabled}");
            }
        }
    }

    /// Turned off in config.toml: said as such on every OS, without asking
    /// llama.cpp for a GPU.
    #[test]
    fn the_gpu_off_in_config_is_the_reason_for_the_cpu() {
        assert_eq!(cpu_only(false), CpuOnly::GpuOffInConfig);
    }

    /// What the windows get: on the CPU for either reason, and which one.
    #[test]
    fn the_windows_get_whether_and_why_the_models_run_on_the_cpu() {
        let fields = |cpu: CpuOnly| (cpu.runs_on_cpu(), cpu.gpu_off_in_config());
        assert_eq!(fields(CpuOnly::No), (false, false));
        assert_eq!(fields(CpuOnly::NoGpuFound), (true, false));
        assert_eq!(fields(CpuOnly::GpuOffInConfig), (true, true));
    }

    /// macOS always has Metal: with the key on, nothing changes there.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_with_the_gpu_on_is_not_cpu_only() {
        assert_eq!(cpu_only(true), CpuOnly::No);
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
