//! Size of the proofread window: 70% of the screen width on first use, then
//! whatever the user last left it at. Sizes are logical points.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fsutil::{self, WriteError};

/// First-use width and height as a fraction of the screen.
pub const DEFAULT_WIDTH_RATIO: f64 = 0.70;
pub const DEFAULT_HEIGHT_RATIO: f64 = 0.60;
/// Must match `minWidth` / `minHeight` of the window in tauri.conf.json.
pub const MIN_WIDTH: f64 = 480.0;
pub const MIN_HEIGHT: f64 = 320.0;
/// Size changes smaller than this are not worth a write.
const SAVE_TOLERANCE: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug)]
pub enum WindowSizeError {
    Read(std::io::Error),
    Write(WriteError),
    Encode(serde_json::Error),
    /// The file exists but does not hold a usable size.
    Invalid,
}

impl std::fmt::Display for WindowSizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => write!(f, "read failed: {error}"),
            Self::Write(error) => write!(f, "write failed: {error}"),
            Self::Encode(error) => write!(f, "encode failed: {error}"),
            Self::Invalid => write!(f, "stored size is not usable"),
        }
    }
}

impl WindowSize {
    fn is_usable(&self) -> bool {
        self.width.is_finite() && self.height.is_finite() && self.width > 0.0 && self.height > 0.0
    }

    /// True when `other` differs enough to be saved again.
    pub fn differs_from(&self, other: &WindowSize) -> bool {
        (self.width - other.width).abs() > SAVE_TOLERANCE
            || (self.height - other.height).abs() > SAVE_TOLERANCE
    }
}

/// Size used when nothing is stored yet.
pub fn default_size(screen: WindowSize) -> WindowSize {
    fit(
        WindowSize {
            width: screen.width * DEFAULT_WIDTH_RATIO,
            height: screen.height * DEFAULT_HEIGHT_RATIO,
        },
        screen,
    )
}

/// The stored size if there is one, otherwise the default; never larger than
/// the screen and never smaller than the minimum.
pub fn initial_size(stored: Option<WindowSize>, screen: WindowSize) -> WindowSize {
    match stored {
        Some(size) if size.is_usable() => fit(size, screen),
        _ => default_size(screen),
    }
}

fn fit(size: WindowSize, screen: WindowSize) -> WindowSize {
    WindowSize {
        width: size.width.min(screen.width).max(MIN_WIDTH),
        height: size.height.min(screen.height).max(MIN_HEIGHT),
    }
}

/// Parses the stored JSON. `None` when it is malformed or not a usable size.
pub fn parse_stored(json: &str) -> Option<WindowSize> {
    serde_json::from_str::<WindowSize>(json)
        .ok()
        .filter(WindowSize::is_usable)
}

/// `Ok(None)` when nothing has been stored yet.
pub fn load(path: &Path) -> Result<Option<WindowSize>, WindowSizeError> {
    match std::fs::read_to_string(path) {
        Ok(json) => parse_stored(&json)
            .map(Some)
            .ok_or(WindowSizeError::Invalid),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(WindowSizeError::Read(error)),
    }
}

pub fn save(path: &Path, size: WindowSize) -> Result<(), WindowSizeError> {
    let json = serde_json::to_string(&size).map_err(WindowSizeError::Encode)?;
    fsutil::write_private_atomically(path, json.as_bytes()).map_err(WindowSizeError::Write)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: WindowSize = WindowSize {
        width: 1728.0,
        height: 1117.0,
    };

    fn size(width: f64, height: f64) -> WindowSize {
        WindowSize { width, height }
    }

    #[test]
    fn default_is_seventy_percent_of_the_screen_width() {
        let default = default_size(SCREEN);
        assert!((default.width - 1728.0 * 0.70).abs() < 1e-9);
        assert!((default.height - 1117.0 * 0.60).abs() < 1e-9);
    }

    #[test]
    fn default_never_goes_below_the_minimum() {
        assert_eq!(
            default_size(size(500.0, 400.0)),
            size(MIN_WIDTH, MIN_HEIGHT)
        );
    }

    #[test]
    fn stored_size_wins_over_the_default() {
        assert_eq!(
            initial_size(Some(size(900.0, 500.0)), SCREEN),
            size(900.0, 500.0)
        );
    }

    #[test]
    fn stored_size_is_clamped_to_the_screen_and_the_minimum() {
        assert_eq!(initial_size(Some(size(5000.0, 4000.0)), SCREEN), SCREEN);
        assert_eq!(
            initial_size(Some(size(10.0, 10.0)), SCREEN),
            size(MIN_WIDTH, MIN_HEIGHT)
        );
    }

    #[test]
    fn missing_or_unusable_stored_size_falls_back_to_the_default() {
        let default = default_size(SCREEN);
        assert_eq!(initial_size(None, SCREEN), default);
        assert_eq!(initial_size(Some(size(f64::NAN, 500.0)), SCREEN), default);
        assert_eq!(initial_size(Some(size(-1.0, 500.0)), SCREEN), default);
    }

    #[test]
    fn parse_stored_accepts_only_usable_sizes() {
        assert_eq!(
            parse_stored(r#"{"width":900.0,"height":500.5}"#),
            Some(size(900.0, 500.5))
        );
        assert_eq!(parse_stored(r#"{"width":0,"height":500}"#), None);
        assert_eq!(parse_stored(r#"{"width":900}"#), None);
        assert_eq!(parse_stored("not json"), None);
    }

    #[test]
    fn small_changes_are_not_worth_saving() {
        let base = size(900.0, 500.0);
        assert!(!base.differs_from(&size(900.2, 500.0)));
        assert!(base.differs_from(&size(901.0, 500.0)));
        assert!(base.differs_from(&size(900.0, 480.0)));
    }

    #[test]
    fn save_then_load_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "nogoji-window-size-test-{}.json",
            std::process::id()
        ));
        save(&path, size(1000.0, 640.0)).expect("save");
        let loaded = load(&path).expect("load");
        std::fs::remove_file(&path).expect("cleanup");
        assert_eq!(loaded, Some(size(1000.0, 640.0)));
    }

    #[test]
    fn load_reports_a_missing_file_as_none() {
        let path = std::env::temp_dir().join("nogoji-window-size-test-missing.json");
        assert!(matches!(load(&path), Ok(None)));
    }
}
