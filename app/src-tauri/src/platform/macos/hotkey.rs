//! How the proofread hotkey looks and which combinations it may not be, on
//! macOS. Parsing and the config.toml form are in `crate::hotkey`.

use tauri_plugin_global_shortcut::{Code, Modifiers};

/// The hotkey when config.toml does not set one.
pub const DEFAULT: &str = "Ctrl+Option+X";

/// (modifier, symbol shown to the user), in display order.
pub const MODIFIER_SYMBOLS: [(Modifiers, &str); 4] = [
    (Modifiers::CONTROL, "⌃"),
    (Modifiers::ALT, "⌥"),
    (Modifiers::SHIFT, "⇧"),
    (Modifiers::SUPER, "⌘"),
];

/// Keys shown with the symbol macOS menus use. Others keep their name
/// (`Space`, `F5`, letters, digits).
pub const KEY_SYMBOLS: &[(Code, &str)] = &[
    (Code::Tab, "⇥"),
    (Code::Enter, "↩"),
    (Code::Escape, "⎋"),
    (Code::Backspace, "⌫"),
    (Code::Delete, "⌦"),
    (Code::ArrowLeft, "←"),
    (Code::ArrowRight, "→"),
    (Code::ArrowUp, "↑"),
    (Code::ArrowDown, "↓"),
    (Code::NumpadEnter, "⌤"),
];

/// What nogoji itself sends to select all, copy and paste (Command+A for
/// `select_all_when_empty`, Command+C, Command+V); they cannot be the
/// hotkey. The modifiers must match exactly.
pub const RESERVED: &[(Modifiers, Code)] = &[
    (Modifiers::SUPER, Code::KeyA),
    (Modifiers::SUPER, Code::KeyC),
    (Modifiers::SUPER, Code::KeyV),
];
