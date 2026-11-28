//! Settings shared between the UI commands and the flow.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::config::Config;
use crate::hotkey::Hotkey;
use crate::paths::AppPaths;
use crate::strength::Strength;
use crate::window_size::WindowSize;

pub struct AppState {
    pub paths: AppPaths,
    inner: Mutex<Inner>,
}

struct Inner {
    config: Config,
    /// The hotkey currently registered with the OS; `None` if registration
    /// failed (then `config.hotkey` is wanted but not active).
    registered: Option<Hotkey>,
    /// Proofread window size as last written to disk (or loaded from it).
    saved_window_size: Option<WindowSize>,
}

impl AppState {
    pub fn new(paths: AppPaths, config: Config) -> Self {
        Self {
            paths,
            inner: Mutex::new(Inner {
                config,
                registered: None,
                saved_window_size: None,
            }),
        }
    }

    /// The data is plain values, so it stays usable after a panic elsewhere.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy; each flow works from the settings it started with.
    pub fn config(&self) -> Config {
        self.lock().config.clone()
    }

    pub fn registered_hotkey(&self) -> Option<Hotkey> {
        self.lock().registered
    }

    pub fn set_registered_hotkey(&self, hotkey: Option<Hotkey>) {
        self.lock().registered = hotkey;
    }

    /// Records a hotkey that is both registered and saved to config.toml.
    pub fn set_active_hotkey(&self, hotkey: Hotkey) {
        let mut inner = self.lock();
        inner.config = Config {
            hotkey,
            ..inner.config.clone()
        };
        inner.registered = Some(hotkey);
    }

    /// Records the select-all option once it is saved to config.toml.
    pub fn set_select_all_when_empty(&self, enabled: bool) {
        let mut inner = self.lock();
        inner.config = Config {
            select_all_when_empty: enabled,
            ..inner.config.clone()
        };
    }

    /// Records the kana-style option once it is saved to config.toml.
    pub fn set_kana_style(&self, enabled: bool) {
        let mut inner = self.lock();
        inner.config = Config {
            kana_style: enabled,
            ..inner.config.clone()
        };
    }

    /// Records the 「この修正を記録する」 state once it is saved to config.toml.
    pub fn set_record_edits(&self, enabled: bool) {
        let mut inner = self.lock();
        inner.config = Config {
            record_edits: enabled,
            ..inner.config.clone()
        };
    }

    /// Records a strength that is saved to config.toml.
    pub fn set_strength(&self, strength: Strength) {
        let mut inner = self.lock();
        inner.config = Config {
            strength,
            ..inner.config.clone()
        };
    }

    pub fn saved_window_size(&self) -> Option<WindowSize> {
        self.lock().saved_window_size
    }

    pub fn set_saved_window_size(&self, size: WindowSize) {
        self.lock().saved_window_size = Some(size);
    }
}
