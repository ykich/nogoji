//! `gpu_enabled = false` survives a mistake elsewhere in config.toml.
//!
//! An invalid file falls back to the defaults, which turn the GPU on. For a
//! user who turned it off because the driver crashes, that would crash
//! again right after the config-problem notice. So, like `record_edits`
//! (off when the file is invalid), the GPU stays off when the invalid file
//! still reads as TOML and says `gpu_enabled = false` itself.

use super::KEY_GPU_ENABLED;

/// Whether an invalid config.toml still turns the GPU off: it parses as
/// TOML and has a top-level boolean `gpu_enabled = false`. Not TOML at all,
/// or the key's own value is the mistake (`"off"`, `0`): false, so the
/// default (the GPU on) is kept.
pub(super) fn gpu_off_in_invalid_file(text: &str) -> bool {
    match text.parse::<toml::Table>() {
        Ok(table) => table.get(KEY_GPU_ENABLED) == Some(&toml::Value::Boolean(false)),
        Err(_not_toml) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::{cleanup, temp_paths};
    use crate::config::{load_or_create, parse, save_strength};
    use crate::strength::Strength;

    #[test]
    fn only_a_boolean_false_in_toml_keeps_the_gpu_off() {
        // Another key is wrong; the GPU key itself is fine.
        assert!(gpu_off_in_invalid_file(
            "gpu_enabled = false\ncopy_timeout_ms = 1\n"
        ));
        assert!(gpu_off_in_invalid_file(
            "gpu_enabled = false\nunknown_key = 1\n"
        ));
        for text in [
            // Not TOML at all.
            "gpu_enabled = false\nhotkey = \n",
            // The key's own value is the mistake.
            "gpu_enabled = \"false\"\n",
            "gpu_enabled = 0\n",
            // Not at the top level.
            "[models]\ngpu_enabled = false\n",
            // On, or absent.
            "gpu_enabled = true\ncopy_timeout_ms = 1\n",
            "copy_timeout_ms = 1\n",
        ] {
            assert!(!gpu_off_in_invalid_file(text), "{text}");
        }
    }

    /// Loaded at startup: the problem is still reported, the other values
    /// are the defaults, and only the GPU stays off.
    #[test]
    fn an_invalid_file_with_the_gpu_off_keeps_it_off() {
        let cases = [
            ("gpu_enabled = false\ncopy_timeout_ms = 1\n", false),
            ("gpu_enabled = \"off\"\ncopy_timeout_ms = 1\n", true),
            ("gpu_enabled = false\nhotkey = \n", true),
        ];
        for (index, (text, gpu_enabled)) in cases.into_iter().enumerate() {
            let paths = temp_paths(&format!("gpu-fallback-{index}"));
            std::fs::create_dir_all(&paths.data_dir).expect("dir");
            std::fs::write(&paths.config_file, text).expect("write");

            let loaded = load_or_create(&paths).expect("load");
            assert!(loaded.problem.is_some(), "{text}");
            assert_eq!(loaded.config.models.gpu_enabled, gpu_enabled, "{text}");
            assert!(!loaded.config.record_edits, "{text}");
            assert_eq!(
                std::fs::read_to_string(&paths.config_file).expect("read"),
                text
            );
            cleanup(&paths);
        }
    }

    /// A save from the settings window keeps `gpu_enabled = false` in a
    /// valid file, and in the fresh file that replaces an invalid one.
    #[test]
    fn a_save_from_the_settings_window_keeps_the_gpu_off() {
        for (index, text) in [
            "gpu_enabled = false\n",
            "gpu_enabled = false\ncopy_timeout_ms = 1\n",
        ]
        .into_iter()
        .enumerate()
        {
            let paths = temp_paths(&format!("gpu-save-{index}"));
            std::fs::create_dir_all(&paths.data_dir).expect("dir");
            std::fs::write(&paths.config_file, text).expect("write");

            save_strength(&paths, Strength::Conservative).expect("save");
            let saved = std::fs::read_to_string(&paths.config_file).expect("read");
            let config = parse(&saved, &paths).expect("valid");
            assert!(!config.models.gpu_enabled, "{saved}");
            assert_eq!(config.strength, Strength::Conservative, "{saved}");
            cleanup(&paths);
        }
    }

    /// Without the key, an invalid file is reset to the template as before
    /// (the GPU on).
    #[test]
    fn a_reset_without_the_key_keeps_the_gpu_on() {
        let paths = temp_paths("gpu-save-reset");
        std::fs::create_dir_all(&paths.data_dir).expect("dir");
        std::fs::write(&paths.config_file, "copy_timeout_ms = 1\n").expect("write");

        save_strength(&paths, Strength::Conservative).expect("save");
        let saved = std::fs::read_to_string(&paths.config_file).expect("read");
        assert!(parse(&saved, &paths).expect("valid").models.gpu_enabled);
        cleanup(&paths);
    }
}
