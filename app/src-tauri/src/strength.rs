//! 修正の強さ: how readily stage 1 (zenz) replaces a word. Pure.
//!
//! Stage 1 replaces a word when the alternative beats the original by at
//! least the threshold (log-probability margin). A lower threshold fixes
//! more same-reading kanji mix-ups, and changes correct text a little more.

use nogoji_model::{SettingsError, Stage1Settings};
use serde::Serialize;

/// The threshold the Python prototype and the evaluation used.
pub const CONSERVATIVE_THRESHOLD: f64 = 3.0;
pub const STRONG_THRESHOLD: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Strength {
    /// 控えめ: change correct text as little as possible.
    Conservative,
    /// 強め: fix more mix-ups, at some cost in correct text changed. The
    /// default since the user found it better in daily use (2026-11-23).
    #[default]
    Strong,
}

/// The words accepted in config.toml and from the settings window.
pub const ALLOWED: [&str; 2] = ["conservative", "strong"];

impl Strength {
    /// Exact, lowercase names only (as written by nogoji itself).
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "conservative" => Some(Self::Conservative),
            "strong" => Some(Self::Strong),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conservative => "conservative",
            Self::Strong => "strong",
        }
    }

    /// The settings nogoji-model takes. Fails only if a constant above were
    /// out of range, which the tests rule out.
    pub fn stage1_settings(self) -> Result<Stage1Settings, SettingsError> {
        Stage1Settings::new(self.stage1_threshold())
    }

    pub fn stage1_threshold(self) -> f64 {
        match self {
            Self::Conservative => CONSERVATIVE_THRESHOLD,
            Self::Strong => STRONG_THRESHOLD,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_names_parse_and_round_trip() {
        for strength in [Strength::Conservative, Strength::Strong] {
            assert_eq!(Strength::parse(strength.as_str()), Some(strength));
        }
        assert_eq!(
            Strength::parse("conservative"),
            Some(Strength::Conservative)
        );
        assert_eq!(Strength::parse("strong"), Some(Strength::Strong));
        assert_eq!(ALLOWED, ["conservative", "strong"]);
    }

    #[test]
    fn other_words_are_not_strengths() {
        for text in ["", "medium", "Strong", " strong", "控えめ"] {
            assert_eq!(Strength::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn stage1_settings_carry_the_threshold() {
        let conservative = Strength::Conservative.stage1_settings().expect("valid");
        assert_eq!(conservative, Stage1Settings::default());
        let strong = Strength::Strong.stage1_settings().expect("valid");
        assert!((strong.threshold() - STRONG_THRESHOLD).abs() < f64::EPSILON);
    }

    #[test]
    fn thresholds_follow_the_decision() {
        // User decision (2026-11-23): strong is the default.
        assert_eq!(Strength::default(), Strength::Strong);
        assert!((Strength::Conservative.stage1_threshold() - 3.0).abs() < f64::EPSILON);
        assert!((Strength::Strong.stage1_threshold() - 2.0).abs() < f64::EPSILON);
    }
}
