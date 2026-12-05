//! How the proofread hotkey looks and which combinations it may not be, on
//! Windows. Parsing and the config.toml form are in `crate::hotkey`.

use tauri_plugin_global_shortcut::{Code, Modifiers};

/// The hotkey when config.toml does not set one: Ctrl+Shift+X (the
/// user's choice after the manual check). Ctrl+Alt+X (Q134) was dropped:
/// on the test PC it was registered yet never reached nogoji (a program
/// with a keyboard hook took it first), and the selected text vanished in
/// Notepad, Sakura Editor and the browser. Ctrl+Alt is also AltGr on
/// some layouts.
pub const DEFAULT: &str = "Ctrl+Shift+X";

/// (modifier, text shown to the user), in display order: written out, so
/// a label reads `Ctrl+Alt+X` as Windows menus write it. hotkey-capture.ts
/// shows the same texts (its 4th column) while keys are held.
pub const MODIFIER_SYMBOLS: [(Modifiers, &str); 4] = [
    (Modifiers::CONTROL, "Ctrl+"),
    (Modifiers::ALT, "Alt+"),
    (Modifiers::SHIFT, "Shift+"),
    (Modifiers::SUPER, "Win+"),
];

/// Keys shown the way Windows menus and keyboards name them. Others keep
/// their name (`Space`, `Tab`, `Enter`, `F5`, letters, digits).
pub const KEY_SYMBOLS: &[(Code, &str)] = &[
    (Code::Escape, "Esc"),
    (Code::Delete, "Del"),
    (Code::ArrowLeft, "←"),
    (Code::ArrowRight, "→"),
    (Code::ArrowUp, "↑"),
    (Code::ArrowDown, "↓"),
];

/// What nogoji itself sends to copy and paste (Ctrl+C, Ctrl+V); they
/// cannot be the hotkey. The modifiers must match exactly.
pub const RESERVED: &[(Modifiers, Code)] = &[
    (Modifiers::CONTROL, Code::KeyC),
    (Modifiers::CONTROL, Code::KeyV),
];

#[cfg(test)]
mod tests {
    use crate::hotkey::Hotkey;

    #[test]
    fn labels_are_written_out_as_windows_menus_write_them() {
        let label = |text: &str| Hotkey::parse(text).expect(text).label();
        assert_eq!(label(super::DEFAULT), "Ctrl+Shift+X");
        assert_eq!(label("Ctrl+Alt+X"), "Ctrl+Alt+X");
        assert_eq!(label("Ctrl+Shift+Space"), "Ctrl+Shift+Space");
        assert_eq!(label("Alt+Super+ArrowUp"), "Alt+Win+↑");
        assert_eq!(label("Ctrl+Alt+Escape"), "Ctrl+Alt+Esc");
        assert_eq!(label("Ctrl+Alt+F5"), "Ctrl+Alt+F5");
    }
}
