//! Loading the backend: the models from config.toml (or the demo
//! transform), and the Japanese message when that fails.

use std::path::{Path, PathBuf};
use std::time::Instant;

use nogoji_model::romaji::RomajiSettings;
use nogoji_model::{Proofreader, ProofreaderConfig};

use super::{Backend, LoadSpec};
use crate::config::ModelSettings;
use crate::engine_state::{self, RequiredFile};
use crate::log;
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
    let models = &spec.models;
    let config = proofreader_config(spec);
    let started = Instant::now();
    match Proofreader::load(&config) {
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

fn failure_message(reason: &str, models: &ModelSettings, config_file: &Path) -> String {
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
    engine_state::load_failure_message(reason, &files, config_file)
}
