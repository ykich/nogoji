//! Hotkey text <-> shortcut. Pure: parsing, validation and formatting only.
//!
//! Accepted text is what `global-hotkey` understands, e.g. `Ctrl+Option+X`,
//! `ctrl+alt+KeyX`, `Cmd+Shift+F5`, `Super+F5`, on every OS. The canonical
//! form written to config.toml is `Ctrl+Option+Shift+Cmd+<key>` on macOS
//! and `Ctrl+Alt+Shift+Super+<key>` on Windows (modifiers in that order).

use std::str::FromStr;

use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

use crate::platform::os::hotkey::{KEY_SYMBOLS, MODIFIER_SYMBOLS, RESERVED};

const SEPARATOR: &str = "+";
const KEY_PREFIX: &str = "Key";
const DIGIT_PREFIX: &str = "Digit";

/// (modifier, name in config.toml), in the order written there. How each
/// is shown, and which combinations are reserved, is the OS module's
/// (`platform::os::hotkey`).
type ModifierNames = [(Modifiers, &'static str); 4];

#[cfg(any(target_os = "macos", test))]
const MACOS_MODIFIER_NAMES: ModifierNames = [
    (Modifiers::CONTROL, "Ctrl"),
    (Modifiers::ALT, "Option"),
    (Modifiers::SHIFT, "Shift"),
    (Modifiers::SUPER, "Cmd"),
];

/// Windows: the names of its keys, as far as `global-hotkey` reads them
/// (it takes `Super` but not `Win` for the Windows key). `Option` and `Cmd`
/// still parse, so a file written with them loads.
#[cfg(any(windows, test))]
const WINDOWS_MODIFIER_NAMES: ModifierNames = [
    (Modifiers::CONTROL, "Ctrl"),
    (Modifiers::ALT, "Alt"),
    (Modifiers::SHIFT, "Shift"),
    (Modifiers::SUPER, "Super"),
];

#[cfg(target_os = "macos")]
const MODIFIER_NAMES: &ModifierNames = &MACOS_MODIFIER_NAMES;
#[cfg(windows)]
const MODIFIER_NAMES: &ModifierNames = &WINDOWS_MODIFIER_NAMES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    /// Not understood; holds the parser's message.
    Unparsable(String),
    /// Shift alone (or no modifier) would swallow ordinary typing.
    NoModifier,
    /// Cmd+A / Cmd+C / Cmd+V are what nogoji sends to select all, copy and
    /// paste (Ctrl on Windows).
    Reserved,
}

/// The words of the hotkey messages that differ by OS.
struct ErrorWords {
    /// The modifiers a hotkey must include one of.
    no_modifier: &'static str,
    /// The combinations nogoji sends itself (see `RESERVED`).
    reserved: &'static str,
}

#[cfg(any(target_os = "macos", test))]
const MACOS_WORDS: ErrorWords = ErrorWords {
    no_modifier: "Control / Option / Command のどれかを含めてください",
    reserved: "⌘A・⌘C・⌘V は nogoji が全選択・コピー・貼り付けに使うため指定できません",
};

#[cfg(any(windows, test))]
const WINDOWS_WORDS: ErrorWords = ErrorWords {
    no_modifier: "Ctrl / Alt / Win のどれかを含めてください",
    reserved: "Ctrl+A・Ctrl+C・Ctrl+V は nogoji が全選択・コピー・貼り付けに使うため指定できません",
};

#[cfg(target_os = "macos")]
const THIS_OS_WORDS: &ErrorWords = &MACOS_WORDS;
#[cfg(windows)]
const THIS_OS_WORDS: &ErrorWords = &WINDOWS_WORDS;

impl HotkeyError {
    /// The message with `words` for the OS.
    fn message(&self, words: &ErrorWords) -> String {
        match self {
            Self::Empty => "ショートカットが空です".to_owned(),
            Self::Unparsable(detail) => format!("ショートカットとして解釈できません ({detail})"),
            Self::NoModifier => words.no_modifier.to_owned(),
            Self::Reserved => words.reserved.to_owned(),
        }
    }
}

impl std::fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(THIS_OS_WORDS))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub shortcut: Shortcut,
}

impl Hotkey {
    /// Parses and validates hotkey text.
    pub fn parse(text: &str) -> Result<Self, HotkeyError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(HotkeyError::Empty);
        }
        let shortcut =
            Shortcut::from_str(text).map_err(|error| HotkeyError::Unparsable(error.to_string()))?;
        let mods = normalize(shortcut.mods);
        let required = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
        if !mods.intersects(required) {
            return Err(HotkeyError::NoModifier);
        }
        if RESERVED.contains(&(mods, shortcut.key)) {
            return Err(HotkeyError::Reserved);
        }
        Ok(Self {
            shortcut: Shortcut::new(Some(mods), shortcut.key),
        })
    }

    /// Form stored in config.toml, e.g. `Ctrl+Option+X` (Windows:
    /// `Ctrl+Alt+X`). Parses back to `self` on every OS.
    pub fn canonical(&self) -> String {
        self.written_with(MODIFIER_NAMES)
    }

    /// The config.toml form with `names` for the modifiers.
    fn written_with(&self, names: &ModifierNames) -> String {
        let mut parts: Vec<String> = names
            .iter()
            .filter(|(modifier, _)| self.shortcut.mods.contains(*modifier))
            .map(|(_, name)| (*name).to_owned())
            .collect();
        parts.push(key_name(self.shortcut.key));
        parts.join(SEPARATOR)
    }

    /// Form shown to the user, e.g. `⌃⌥X`.
    pub fn label(&self) -> String {
        let symbols: String = MODIFIER_SYMBOLS
            .iter()
            .filter(|(modifier, _)| self.shortcut.mods.contains(*modifier))
            .map(|(_, symbol)| *symbol)
            .collect();
        format!("{symbols}{}", key_label(self.shortcut.key))
    }
}

/// On macOS `META` and `SUPER` both mean Command; keep only `SUPER`.
fn normalize(mods: Modifiers) -> Modifiers {
    if mods.contains(Modifiers::META) {
        (mods - Modifiers::META) | Modifiers::SUPER
    } else {
        mods
    }
}

/// The symbol from [`KEY_SYMBOLS`], or the key's name.
fn key_label(key: Code) -> String {
    KEY_SYMBOLS
        .iter()
        .find(|(code, _)| *code == key)
        .map_or_else(|| key_name(key), |(_, symbol)| (*symbol).to_owned())
}

/// `KeyX` -> `X`, `Digit1` -> `1`, everything else as is (`F5`, `Space`).
fn key_name(key: Code) -> String {
    let name = key.to_string();
    for prefix in [KEY_PREFIX, DIGIT_PREFIX] {
        if let Some(rest) = name.strip_prefix(prefix) {
            if rest.chars().count() == 1 {
                return rest.to_owned();
            }
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Hotkey {
        Hotkey::parse(text).expect("valid hotkey")
    }

    /// The config.toml form on macOS.
    fn mac(text: &str) -> String {
        parsed(text).written_with(&MACOS_MODIFIER_NAMES)
    }

    /// The config.toml form on Windows.
    fn windows(text: &str) -> String {
        parsed(text).written_with(&WINDOWS_MODIFIER_NAMES)
    }

    #[test]
    fn default_style_text_is_accepted() {
        let hotkey = parsed("Ctrl+Option+X");
        assert_eq!(hotkey.shortcut.mods, Modifiers::CONTROL | Modifiers::ALT);
        assert_eq!(hotkey.shortcut.key, Code::KeyX);
    }

    #[test]
    fn spelling_variants_mean_the_same_shortcut() {
        let expected = parsed("Ctrl+Option+X");
        for text in [
            "ctrl+alt+KeyX",
            "CONTROL+OPTION+x",
            " Option + Ctrl + KeyX ",
        ] {
            assert_eq!(parsed(text), expected, "{text}");
        }
    }

    #[test]
    fn text_built_by_the_settings_window_is_accepted() {
        // settings.ts sends modifier names plus `KeyboardEvent.code`.
        assert_eq!(mac("Ctrl+Option+Shift+Cmd+KeyJ"), "Ctrl+Option+Shift+Cmd+J");
        assert_eq!(mac("Cmd+Shift+Digit1"), "Shift+Cmd+1");
        assert_eq!(mac("Option+F5"), "Option+F5");
        assert_eq!(mac("Ctrl+Space"), "Ctrl+Space");
    }

    #[test]
    fn windows_writes_alt_and_super() {
        assert_eq!(
            windows("Ctrl+Option+Shift+Cmd+KeyJ"),
            "Ctrl+Alt+Shift+Super+J"
        );
        assert_eq!(windows("Cmd+Shift+Digit1"), "Shift+Super+1");
        assert_eq!(windows("Option+F5"), "Alt+F5");
        assert_eq!(windows("Ctrl+Alt+KeyX"), "Ctrl+Alt+X");
        assert_eq!(windows("Ctrl+Space"), "Ctrl+Space");
    }

    /// Either OS's file loads on either OS: each written form parses back
    /// to the same shortcut, and both spellings are taken.
    #[test]
    fn both_written_forms_parse_back_to_the_same_shortcut() {
        for text in [
            "Ctrl+Option+Shift+Cmd+KeyJ",
            "Option+F5",
            "Cmd+Tab",
            "Ctrl+Space",
        ] {
            let hotkey = parsed(text);
            assert_eq!(parsed(&mac(text)), hotkey, "{text}");
            assert_eq!(parsed(&windows(text)), hotkey, "{text}");
        }
        assert_eq!(parsed("Ctrl+Alt+X"), parsed("Ctrl+Option+X"));
        assert_eq!(parsed("Super+Shift+J"), parsed("Cmd+Shift+J"));
    }

    #[test]
    fn the_written_form_uses_this_os_names() {
        assert_eq!(
            parsed("Ctrl+Option+X").canonical(),
            parsed("Ctrl+Option+X").written_with(MODIFIER_NAMES)
        );
    }

    #[test]
    fn canonical_form_parses_back_to_the_same_shortcut() {
        for text in [
            "Ctrl+Option+X",
            "Cmd+Shift+KeyJ",
            "Option+F5",
            "Ctrl+Space",
            "Ctrl+Digit0",
        ] {
            let hotkey = parsed(text);
            assert_eq!(parsed(&hotkey.canonical()), hotkey, "{text}");
        }
    }

    #[test]
    fn ctrl_shift_space_is_parsed() {
        let hotkey = parsed("Ctrl+Shift+Space");
        assert_eq!(hotkey.shortcut.key, Code::Space);
        assert_eq!(hotkey.shortcut.mods, Modifiers::CONTROL | Modifiers::SHIFT);
        assert_eq!(hotkey.canonical(), "Ctrl+Shift+Space");
    }

    #[test]
    fn non_character_keys_with_a_modifier_are_accepted() {
        // Names as settings.ts sends them (`KeyboardEvent.code`).
        for (text, canonical) in [
            ("Ctrl+Shift+Space", "Ctrl+Shift+Space"),
            ("Option+Tab", "Option+Tab"),
            ("Cmd+Shift+Enter", "Shift+Cmd+Enter"),
            ("Ctrl+Option+ArrowUp", "Ctrl+Option+ArrowUp"),
            ("Ctrl+F5", "Ctrl+F5"),
            ("Ctrl+Escape", "Ctrl+Escape"),
            ("Option+Backspace", "Option+Backspace"),
        ] {
            let hotkey = parsed(text);
            assert_eq!(mac(text), canonical, "{text}");
            assert_eq!(parsed(&hotkey.canonical()), hotkey, "{text}");
        }
    }

    #[test]
    fn a_lone_key_or_shift_only_stays_rejected() {
        for text in [
            "Space",
            "Shift+Space",
            "Tab",
            "Enter",
            "F5",
            "Shift+ArrowUp",
        ] {
            assert_eq!(Hotkey::parse(text), Err(HotkeyError::NoModifier), "{text}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn labels_use_mac_symbols_for_non_character_keys() {
        assert_eq!(parsed("Ctrl+Shift+Space").label(), "⌃⇧Space");
        assert_eq!(parsed("Option+Tab").label(), "⌥⇥");
        assert_eq!(parsed("Cmd+Enter").label(), "⌘↩");
        assert_eq!(parsed("Ctrl+ArrowLeft").label(), "⌃←");
        assert_eq!(parsed("Ctrl+ArrowUp").label(), "⌃↑");
        assert_eq!(parsed("Ctrl+Escape").label(), "⌃⎋");
        assert_eq!(parsed("Option+Backspace").label(), "⌥⌫");
        assert_eq!(parsed("Ctrl+F5").label(), "⌃F5");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn label_uses_mac_symbols() {
        assert_eq!(parsed("Ctrl+Option+X").label(), "⌃⌥X");
        assert_eq!(parsed("Cmd+Shift+KeyJ").label(), "⇧⌘J");
    }

    #[cfg(windows)]
    #[test]
    fn labels_spell_out_the_modifiers_on_windows() {
        assert_eq!(parsed("Ctrl+Option+X").label(), "Ctrl+Alt+X");
        assert_eq!(parsed("Ctrl+Shift+Space").label(), "Ctrl+Shift+Space");
        assert_eq!(parsed("Ctrl+F5").label(), "Ctrl+F5");
    }

    #[test]
    fn empty_text_is_rejected() {
        assert_eq!(Hotkey::parse(""), Err(HotkeyError::Empty));
        assert_eq!(Hotkey::parse("   "), Err(HotkeyError::Empty));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        for text in ["Ctrl+Option+NoSuchKey", "Ctrl+", "Ctrl+Option"] {
            assert!(
                matches!(Hotkey::parse(text), Err(HotkeyError::Unparsable(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn a_key_without_ctrl_option_or_cmd_is_rejected() {
        assert_eq!(Hotkey::parse("X"), Err(HotkeyError::NoModifier));
        assert_eq!(Hotkey::parse("Shift+X"), Err(HotkeyError::NoModifier));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn copy_and_paste_shortcuts_are_rejected() {
        assert_eq!(Hotkey::parse("Cmd+C"), Err(HotkeyError::Reserved));
        assert_eq!(Hotkey::parse("Cmd+KeyV"), Err(HotkeyError::Reserved));
        assert!(Hotkey::parse("Cmd+Shift+V").is_ok());
        assert!(Hotkey::parse("Ctrl+C").is_ok());
    }

    /// nogoji sends Cmd+A itself (select_all_when_empty).
    #[cfg(target_os = "macos")]
    #[test]
    fn the_select_all_shortcut_is_rejected() {
        assert_eq!(Hotkey::parse("Cmd+A"), Err(HotkeyError::Reserved));
        assert_eq!(Hotkey::parse("Cmd+KeyA"), Err(HotkeyError::Reserved));
        assert!(Hotkey::parse("Cmd+Shift+A").is_ok());
        assert!(Hotkey::parse("Ctrl+A").is_ok());
    }

    /// The defaults stay valid next to the reserved keys.
    #[test]
    fn both_os_defaults_are_valid_hotkeys() {
        for default in ["Ctrl+Option+X", "Ctrl+Shift+X"] {
            assert!(Hotkey::parse(default).is_ok(), "{default}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn copy_and_paste_shortcuts_are_rejected() {
        assert_eq!(Hotkey::parse("Ctrl+C"), Err(HotkeyError::Reserved));
        assert_eq!(Hotkey::parse("Ctrl+KeyV"), Err(HotkeyError::Reserved));
        assert!(Hotkey::parse("Ctrl+Shift+V").is_ok());
    }

    #[test]
    fn error_messages_are_japanese_and_keep_the_detail() {
        let message = HotkeyError::Unparsable("detail-xyz".to_owned()).to_string();
        assert!(message.contains("detail-xyz"));
    }

    #[test]
    fn the_macos_messages_name_the_mac_keys() {
        assert_eq!(
            HotkeyError::NoModifier.message(&MACOS_WORDS),
            "Control / Option / Command のどれかを含めてください"
        );
        assert_eq!(
            HotkeyError::Reserved.message(&MACOS_WORDS),
            "⌘A・⌘C・⌘V は nogoji が全選択・コピー・貼り付けに使うため指定できません"
        );
    }

    #[test]
    fn the_windows_messages_name_ctrl_alt_and_win() {
        assert_eq!(
            HotkeyError::NoModifier.message(&WINDOWS_WORDS),
            "Ctrl / Alt / Win のどれかを含めてください"
        );
        assert_eq!(
            HotkeyError::Reserved.message(&WINDOWS_WORDS),
            "Ctrl+A・Ctrl+C・Ctrl+V は nogoji が全選択・コピー・貼り付けに使うため指定できません"
        );
        for error in [HotkeyError::NoModifier, HotkeyError::Reserved] {
            let message = error.message(&WINDOWS_WORDS);
            for mac in ["⌘", "Option", "Command"] {
                assert!(!message.contains(mac), "{message}");
            }
        }
    }

    #[test]
    fn the_shown_message_uses_this_os_words() {
        assert_eq!(
            HotkeyError::NoModifier.to_string(),
            HotkeyError::NoModifier.message(THIS_OS_WORDS)
        );
    }
}
