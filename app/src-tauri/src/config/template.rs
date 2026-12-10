//! The text of a new config.toml. A few words differ by OS (the keys
//! nogoji sends, example hotkeys, the models folder); the rest is shared.

use super::{
    DEFAULT_COPY_TIMEOUT_MS, DEFAULT_GPU_ENABLED, DEFAULT_HOTKEY, DEFAULT_KANA_STYLE,
    DEFAULT_PASTE_DELAY_MS, DEFAULT_Q_MODEL, DEFAULT_RESTORE_DELAY_MS, DEFAULT_ROMAJI_ENABLED,
    DEFAULT_SELECT_ALL_WHEN_EMPTY, DEFAULT_STAGE2_ENABLED, DEFAULT_STRENGTH, DEFAULT_SUDACHI_DICT,
    DEFAULT_ZENZ_MODEL, KEY_COPY_TIMEOUT, KEY_GPU_ENABLED, KEY_HOTKEY, KEY_KANA_STYLE,
    KEY_PASTE_DELAY, KEY_Q_MODEL, KEY_RESTORE_DELAY, KEY_ROMAJI_ENABLED, KEY_SELECT_ALL_WHEN_EMPTY,
    KEY_STAGE2_ENABLED, KEY_STRENGTH, KEY_SUDACHI_DICT, KEY_ZENZ_MODEL,
};

/// The words of the template that differ by OS.
pub(super) struct OsWords {
    /// Two hotkeys shown as examples of how to write one.
    pub hotkey_examples: [&'static str; 2],
    /// The key combination that copies, as shown to the user.
    pub copy: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
    /// The comment on `models_dir`, with a commented-out example (no final
    /// newline).
    pub models_dir_lines: &'static str,
}

/// macOS: the text written before the template had OS words, unchanged.
#[cfg(any(target_os = "macos", test))]
pub(super) const MACOS: OsWords = OsWords {
    hotkey_examples: ["Ctrl+Option+X", "Cmd+Shift+J"],
    copy: "⌘C",
    paste: "⌘V",
    select_all: "⌘A",
    models_dir_lines: "\
# モデルを置くフォルダ。指定しなければ、設定ファイルと同じ場所の models を使います。
# models_dir = \"~/Library/Application Support/nogoji/models\"",
};

/// Windows: no Ctrl+Alt example (it is AltGr on some layouts). The
/// default models folder (`%LOCALAPPDATA%\nogoji\models`, see `AppPaths`)
/// is named but not given as an example: written out, a path that only
/// looks the same (a redirected folder) would count as another place and
/// skip the download. A `\` in a TOML string starts an escape, so the
/// example uses `/`.
#[cfg(any(windows, test))]
pub(super) const WINDOWS: OsWords = OsWords {
    hotkey_examples: ["Ctrl+Shift+J", "Ctrl+Shift+F9"],
    copy: "Ctrl+C",
    paste: "Ctrl+V",
    select_all: "Ctrl+A",
    models_dir_lines: "\
# モデルを置くフォルダ。指定しなければ、%LOCALAPPDATA%\\nogoji\\models を使います（設定ファイルとは別の場所です）。
# その場所のままでよければ、書かないでください。
# 別の場所を書くと、モデルはダウンロードしません。そこに置いたモデルを使います。
# 区切りは / で書きます。
# models_dir = \"D:/nogoji-models\"",
};

#[cfg(target_os = "macos")]
const THIS_OS: &OsWords = &MACOS;
#[cfg(windows)]
const THIS_OS: &OsWords = &WINDOWS;

/// The file created on first launch. `feedback_enabled` and `record_edits`
/// are left out on purpose: recording is a developer option (TESTING.md),
/// and both keys fall back to their defaults when absent.
pub fn default_text() -> String {
    text_for(THIS_OS, DEFAULT_HOTKEY)
}

/// The template with `words` for the OS and `hotkey` as the value written
/// (the OS's default; a parameter so tests can build any OS's text).
pub(super) fn text_for(words: &OsWords, hotkey: &str) -> String {
    let OsWords {
        hotkey_examples: [example, other_example],
        copy,
        paste,
        select_all,
        models_dir_lines,
    } = words;
    format!(
        "\
# nogoji の設定ファイルです。書き換えたら nogoji を起動し直してください。

# 文章を修正するショートカット。設定画面からも変更できます。
# 書き方の例: \"{example}\"、\"{other_example}\"
{KEY_HOTKEY} = \"{hotkey}\"

# コピー ({copy}) を送ってから、選択した文章が届くのを待つ上限 (ミリ秒)。
{KEY_COPY_TIMEOUT} = {DEFAULT_COPY_TIMEOUT_MS}

# 貼り付け ({paste}) を送ってから、元のクリップボードへ戻すまでの待ち (ミリ秒)。
{KEY_RESTORE_DELAY} = {DEFAULT_RESTORE_DELAY_MS}

# 元のアプリが前面に戻ってから、貼り付けを送るまでの追加の待ち (ミリ秒)。
{KEY_PASTE_DELAY} = {DEFAULT_PASTE_DELAY_MS}

{models_dir_lines}

# モデルと辞書のファイル。models_dir からの相対名か、絶対パスで書きます。
{KEY_ZENZ_MODEL} = \"{DEFAULT_ZENZ_MODEL}\"
{KEY_Q_MODEL} = \"{DEFAULT_Q_MODEL}\"
{KEY_SUDACHI_DICT} = \"{DEFAULT_SUDACHI_DICT}\"

# 段階2（小さな言語モデルでの見直し）を使うか。false にすると段階1 だけで修正します。
{KEY_STAGE2_ENABLED} = {DEFAULT_STAGE2_ENABLED}

# 英字のまま残った打ち間違い（例: 詳細はmール → メール）を、ローマ字に戻して修正するか。
{KEY_ROMAJI_ENABLED} = {DEFAULT_ROMAJI_ENABLED}

# モデルを GPU で動かすか。GPU のドライバの不具合で nogoji が落ちたり、動かなかったりするときは
# false にします（CPU で動かすので、文章の修正に数秒かかります）。
{KEY_GPU_ENABLED} = {DEFAULT_GPU_ENABLED}

# 修正の強さ。\"conservative\"（控えめ。正しい文をなるべく変えない）か \"strong\"（強め。同じ読みの漢字の
# 取り違えをもっと修正する。正しい文を変えることも少し増える）。設定画面からも変えられます。
{KEY_STRENGTH} = \"{DEFAULT_STRENGTH}\"

# 何も選んでいないときに、カーソルのある入力欄の全文を修正するか（{select_all} を送ってから読み取ります）。
# 設定画面からも変えられます。やめた（Esc）ときは選択を解き、カーソルは文の末尾に移ります。
{KEY_SELECT_ALL_WHEN_EMPTY} = {DEFAULT_SELECT_ALL_WHEN_EMPTY}

# ひらがなで書くのがふつうの語を、最後にひらがなにするか（例: 殆ど → ほとんど、書いて下さい → 書いてください）。
# 修正の強さには関わりません。設定画面からも変えられます。
{KEY_KANA_STYLE} = {DEFAULT_KANA_STYLE}
"
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::{parse, Config};
    use crate::hotkey::Hotkey;
    use crate::paths::AppPaths;

    fn paths() -> AppPaths {
        let data = Path::new("/Users/u/Data");
        AppPaths::new(data, data, Path::new("/Users/u"))
    }

    fn fields(words: &OsWords) -> [&'static str; 6] {
        let [example, other_example] = words.hotkey_examples;
        [
            example,
            other_example,
            words.copy,
            words.paste,
            words.select_all,
            words.models_dir_lines,
        ]
    }

    /// Both OS texts are valid config files that change nothing, and their
    /// example hotkeys are ones the parser takes.
    #[test]
    fn every_os_text_parses_to_the_defaults() {
        let defaults = Config::defaults(&paths()).expect("defaults");
        for words in [&MACOS, &WINDOWS] {
            let text = text_for(words, DEFAULT_HOTKEY);
            assert_eq!(parse(&text, &paths()).expect("valid"), defaults, "{text}");
            for example in words.hotkey_examples {
                Hotkey::parse(example).expect(example);
            }
        }
    }

    /// Not in the settings window: the file is the only place that names
    /// the key, so both OS texts carry it with its default and say when to
    /// turn it off.
    #[test]
    fn every_os_text_names_the_gpu_key_and_when_to_turn_it_off() {
        for words in [&MACOS, &WINDOWS] {
            let text = text_for(words, DEFAULT_HOTKEY);
            assert!(text.contains("\ngpu_enabled = true\n"), "{text}");
            assert!(text.contains("ドライバの不具合"), "{text}");
            assert!(text.contains("false にします"), "{text}");
        }
    }

    #[test]
    fn the_windows_words_name_no_mac_keys_or_folders() {
        for field in fields(&WINDOWS) {
            for mac in ["⌘", "Option", "Cmd", "Library"] {
                assert!(!field.contains(mac), "{field}");
            }
        }
        // Only the examples avoid Ctrl+Alt (AltGr on some layouts); the
        // default written on the `hotkey` line may be anything.
        for example in WINDOWS.hotkey_examples {
            assert!(!example.contains("Ctrl+Alt"), "{example}");
        }
        // The default folder is the local one, not the roaming data folder,
        // and it is not offered as a value to write.
        let lines = WINDOWS.models_dir_lines;
        assert!(lines.contains("%LOCALAPPDATA%\\nogoji\\models"), "{lines}");
        assert!(lines.contains("書かないでください"), "{lines}");
        assert!(!lines.contains("models_dir = \"~"), "{lines}");
    }

    /// The Windows default is Ctrl+Shift+X now (see `platform::os::hotkey`),
    /// but the value on the `hotkey` line may be any hotkey: with Ctrl+Alt+X
    /// (the old Windows default) the text is still a valid file with that
    /// hotkey, and its examples still avoid Ctrl+Alt.
    #[test]
    fn the_windows_text_takes_a_ctrl_alt_default() {
        let text = text_for(&WINDOWS, "Ctrl+Alt+X");
        assert!(text.contains("hotkey = \"Ctrl+Alt+X\"\n"), "{text}");
        assert_eq!(text.matches("Ctrl+Alt").count(), 1, "{text}");
        let config = parse(&text, &paths()).expect("valid");
        assert_eq!(config.hotkey, Hotkey::parse("Ctrl+Alt+X").expect("hotkey"));
    }

    /// The macOS file as it was before the template had OS words, byte for
    /// byte, plus the `gpu_enabled` entry added later.
    #[cfg(target_os = "macos")]
    const MACOS_TEXT: &str = r#"# nogoji の設定ファイルです。書き換えたら nogoji を起動し直してください。

# 文章を修正するショートカット。設定画面からも変更できます。
# 書き方の例: "Ctrl+Option+X"、"Cmd+Shift+J"
hotkey = "Ctrl+Option+X"

# コピー (⌘C) を送ってから、選択した文章が届くのを待つ上限 (ミリ秒)。
copy_timeout_ms = 500

# 貼り付け (⌘V) を送ってから、元のクリップボードへ戻すまでの待ち (ミリ秒)。
restore_delay_ms = 300

# 元のアプリが前面に戻ってから、貼り付けを送るまでの追加の待ち (ミリ秒)。
paste_delay_ms = 100

# モデルを置くフォルダ。指定しなければ、設定ファイルと同じ場所の models を使います。
# models_dir = "~/Library/Application Support/nogoji/models"

# モデルと辞書のファイル。models_dir からの相対名か、絶対パスで書きます。
zenz_model = "zenz-v3.2-small-Q5_K_M.gguf"
q_model = "nogoji-proofread-v1-Q8_0.gguf"
sudachi_dict = "system.dic"

# 段階2（小さな言語モデルでの見直し）を使うか。false にすると段階1 だけで修正します。
stage2_enabled = true

# 英字のまま残った打ち間違い（例: 詳細はmール → メール）を、ローマ字に戻して修正するか。
romaji_enabled = true

# モデルを GPU で動かすか。GPU のドライバの不具合で nogoji が落ちたり、動かなかったりするときは
# false にします（CPU で動かすので、文章の修正に数秒かかります）。
gpu_enabled = true

# 修正の強さ。"conservative"（控えめ。正しい文をなるべく変えない）か "strong"（強め。同じ読みの漢字の
# 取り違えをもっと修正する。正しい文を変えることも少し増える）。設定画面からも変えられます。
strength = "strong"

# 何も選んでいないときに、カーソルのある入力欄の全文を修正するか（⌘A を送ってから読み取ります）。
# 設定画面からも変えられます。やめた（Esc）ときは選択を解き、カーソルは文の末尾に移ります。
select_all_when_empty = false

# ひらがなで書くのがふつうの語を、最後にひらがなにするか（例: 殆ど → ほとんど、書いて下さい → 書いてください）。
# 修正の強さには関わりません。設定画面からも変えられます。
kana_style = true
"#;

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_file_is_unchanged_byte_for_byte() {
        assert_eq!(default_text(), MACOS_TEXT);
        assert_eq!(text_for(&MACOS, "Ctrl+Option+X"), MACOS_TEXT);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_file_keeps_its_mac_words() {
        let text = default_text();
        for field in fields(&MACOS) {
            assert!(text.contains(field), "{field}");
        }
        assert!(text.contains("hotkey = \"Ctrl+Option+X\""));
    }
}
