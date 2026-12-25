//! `gpu_enabled = false` survives a mistake elsewhere in config.toml.
//!
//! An invalid file falls back to the defaults, which turn the GPU on. For a
//! user who turned it off because the driver crashes, that would crash
//! again right after the config-problem notice. So, like `record_edits`
//! (off when the file is invalid), the GPU stays off when the invalid file
//! says `gpu_enabled = false` itself: as TOML when it reads as TOML, and
//! line by line when it does not (a Windows path with `\U` in it, or an
//! unquoted value, makes the whole file unreadable as TOML).

use super::KEY_GPU_ENABLED;

const BOM: char = '\u{feff}';
const MULTI_LINE_QUOTES: [&str; 2] = ["\"\"\"", "'''"];
/// Whitespace in TOML: only space and tab (a full-width space is not).
const TOML_WHITESPACE: [char; 2] = [' ', '\t'];

/// Whether an invalid config.toml still turns the GPU off: a top-level
/// boolean `gpu_enabled = false`. When the key's own value is the mistake
/// (`"false"`, `0`), false, so the default (the GPU on) is kept.
pub(super) fn gpu_off_in_invalid_file(text: &str) -> bool {
    match text.parse::<toml::Table>() {
        Ok(table) => table.get(KEY_GPU_ENABLED) == Some(&toml::Value::Boolean(false)),
        Err(_not_toml) => gpu_off_in_lines(text),
    }
}

/// For a file that is not TOML: a line `gpu_enabled = false` (spaces, tabs
/// and a trailing comment allowed) before the first table header (which may
/// be indented with any whitespace, a full-width space included). Comment
/// lines are skipped, and so are lines inside a multi-line string, told by
/// following the quotes of each line ([`open_at_line_end`]): quotes in a
/// comment or in a one-line string do not open one.
///
/// Known limits (the file is broken, so this is a guess; a wrong guess only
/// keeps the default, the GPU on, or runs on the CPU):
/// - a line inside a multi-line array that starts with `[` is taken as a
///   table header, so the search ends there;
/// - a quoted key (`"gpu_enabled" = false`) is not recognised;
/// - an unterminated one-line string ends at the end of its line;
/// - an unquoted value with an odd number of quotes before a multi-line
///   opener on the same line (`note = it's '''`) hides the opener, so a
///   `gpu_enabled = false` line inside that string is read as real (the
///   safe side: the CPU).
fn gpu_off_in_lines(text: &str) -> bool {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let mut open_quote: Option<&str> = None;
    for line in text.lines() {
        if open_quote.is_none() {
            // Any whitespace before a header, a full-width space included:
            // a header missed would read the keys under it as top-level.
            if line.trim_start().starts_with('[') {
                return false;
            }
            let line = line.trim_matches(TOML_WHITESPACE);
            if line.starts_with('#') {
                continue;
            }
            if is_gpu_off_line(line) {
                return true;
            }
        }
        open_quote = open_at_line_end(line, open_quote);
    }
    false
}

/// `gpu_enabled = false`, optionally followed by a `#` comment.
fn is_gpu_off_line(line: &str) -> bool {
    let value = line
        .strip_prefix(KEY_GPU_ENABLED)
        .map(|rest| rest.trim_start_matches(TOML_WHITESPACE))
        .and_then(|rest| rest.strip_prefix('='))
        .map(|rest| rest.trim_start_matches(TOML_WHITESPACE))
        .and_then(|rest| rest.strip_prefix("false"))
        .map(|rest| rest.trim_start_matches(TOML_WHITESPACE));
    matches!(value, Some(rest) if rest.is_empty() || rest.starts_with('#'))
}

/// The multi-line string delimiter still open at the end of `line`, given
/// the one open at its start. Outside strings, a `#` ends the line (a
/// comment); one-line strings are skipped to their closing quote.
fn open_at_line_end(line: &str, open_at_start: Option<&'static str>) -> Option<&'static str> {
    let mut rest = line;
    let mut open = open_at_start;
    loop {
        if let Some(quote) = open {
            let Some(end) = string_end(rest, quote) else {
                return open;
            };
            rest = &rest[end..];
            open = None;
        }
        let start = rest.find(['"', '\'', '#'])?;
        rest = &rest[start..];
        if rest.starts_with('#') {
            return None;
        }
        let multi_line = MULTI_LINE_QUOTES
            .into_iter()
            .find(|quote| rest.starts_with(quote));
        if let Some(quote) = multi_line {
            rest = &rest[quote.len()..];
            open = Some(quote);
        } else {
            // A one-line string: `"` or `'`, both one byte.
            let quote = &rest[..1];
            rest = &rest[1..];
            rest = &rest[string_end(rest, quote)?..];
        }
    }
}

/// The byte index right after the `quote` that closes a string whose text
/// starts `text`, or `None` when it does not close in `text`. A backslash
/// escapes the next character in basic (`"`) strings, not in literal (`'`)
/// ones. A multi-line delimiter takes up to two more quotes with it, as
/// TOML allows (`""""` ends a string whose text ends with `"`).
fn string_end(text: &str, quote: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let delimiter = quote.as_bytes();
    let escapes = delimiter.first() == Some(&b'"');
    let mut index = 0;
    while index < bytes.len() {
        if escapes && bytes[index] == b'\\' {
            index += 2;
        } else if bytes[index..].starts_with(delimiter) {
            let mut end = index + delimiter.len();
            if delimiter.len() > 1 {
                let extra = bytes[end..]
                    .iter()
                    .take(2)
                    .take_while(|&&byte| byte == delimiter[0])
                    .count();
                end += extra;
            }
            return Some(end);
        } else {
            index += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::{cleanup, temp_paths};
    use crate::config::{default_text, load_or_create, parse, reset_text, save_strength};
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
            // Not TOML at all: the line still says so.
            ("gpu_enabled = false\nhotkey = \n", false),
            ("gpu_enabled = \"false\"\nhotkey = \n", true),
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

    /// Not TOML at all: the line-based fallback. Each case is a file that
    /// does not parse, with whether the GPU stays off.
    #[test]
    fn a_file_that_is_not_toml_keeps_the_gpu_off_only_on_a_plain_false_line() {
        let cases = [
            // A Windows path with `\U` (an invalid escape).
            (
                "gpu_enabled = false\nzenz_model = \"C:\\Users\\me\\m.gguf\"\n",
                true,
            ),
            // An unquoted value, the key after it.
            ("strength = strong\ngpu_enabled = false\n", true),
            // Spaces, a comment after the value.
            ("strength = strong\n  gpu_enabled=false   # CPU\n", true),
            // CRLF line endings and a UTF-8 BOM.
            ("\u{feff}gpu_enabled = false\r\nstrength = strong\r\n", true),
            // The value is not the boolean false.
            ("strength = strong\ngpu_enabled = \"false\"\n", false),
            ("strength = strong\ngpu_enabled = 0\n", false),
            ("strength = strong\ngpu_enabled = falsey\n", false),
            ("strength = strong\ngpu_enabled = true\n", false),
            // Commented out, or another key.
            ("strength = strong\n# gpu_enabled = false\n", false),
            ("strength = strong\ngpu_enabled_x = false\n", false),
            // After a table header.
            ("strength = strong\n[models]\ngpu_enabled = false\n", false),
            (
                "strength = strong\n  [[models]]\ngpu_enabled = false\n",
                false,
            ),
            // Inside a multi-line string.
            (
                "strength = strong\nnote = \"\"\"\ngpu_enabled = false\n\"\"\"\n",
                false,
            ),
            (
                "strength = strong\nnote = '''\ngpu_enabled = false\n'''\n",
                false,
            ),
            // After a multi-line string that ended.
            (
                "note = \"\"\"\nx\n\"\"\"\nstrength = strong\ngpu_enabled = false\n",
                true,
            ),
            // Nothing.
            ("strength = strong\n", false),
        ];
        for (text, off) in cases {
            assert!(text.parse::<toml::Table>().is_err(), "{text:?}");
            assert_eq!(gpu_off_in_invalid_file(text), off, "{text:?}");
        }
    }

    /// Not TOML: quotes in comments and in one-line strings do not open a
    /// multi-line string, and only spaces and tabs count as whitespace
    /// around the key (before a table header, a full-width space does too).
    #[test]
    fn the_line_based_fallback_handles_quotes_comments_and_indentation() {
        let cases = [
            // `'''` in comment lines: the header is still a header.
            (
                "strength = strong\n# raw は ''' で囲む\n[models]\n# 例: '''\ngpu_enabled = false\n",
                false,
            ),
            // `"""` in a comment line does not hide the key below it.
            (
                "strength = strong\n# \"\"\" starts a note\ngpu_enabled = false\n",
                true,
            ),
            // `"""` in a comment after a value.
            ("strength = strong # \"\"\"\ngpu_enabled = false\n", true),
            // `'''` and `"""` inside one-line strings.
            ("strength = strong\nnote = \"'''\"\ngpu_enabled = false\n", true),
            ("strength = strong\nnote = '\"\"\"'\ngpu_enabled = false\n", true),
            // A `#` inside a one-line string is not a comment.
            (
                "strength = strong\nnote = \"#\" \"\"\"\ngpu_enabled = false\n\"\"\"\n",
                false,
            ),
            // An escaped quote does not close a multi-line basic string.
            (
                "strength = strong\nnote = \"\"\"\nsay \\\"\"\"\ngpu_enabled = false\n\"\"\"\n",
                false,
            ),
            // A multi-line string opened and closed on one line.
            ("strength = strong\nnote = '''x'''\ngpu_enabled = false\n", true),
            // A full-width space is not TOML whitespace.
            ("strength = strong\n\u{3000}gpu_enabled = false\n", false),
            ("strength = strong\ngpu_enabled =\u{3000}false\n", false),
            // Tabs are.
            ("strength = strong\n\tgpu_enabled\t=\tfalse\t# CPU\n", true),
            // A header indented with a full-width space is still a header.
            (
                "strength = strong\n\u{3000}[models]\ngpu_enabled = false\n",
                false,
            ),
        ];
        for (text, off) in cases {
            assert!(text.parse::<toml::Table>().is_err(), "{text:?}");
            assert_eq!(gpu_off_in_invalid_file(text), off, "{text:?}");
        }
    }

    /// Not TOML: how the quote scanner closes, carries and reopens
    /// multi-line strings, and that broken quotes neither panic nor turn
    /// the GPU off.
    #[test]
    fn the_line_based_fallback_follows_multi_line_strings_and_broken_quotes() {
        let cases = [
            // Closing with four and five quotes.
            (
                "strength = strong\nnote = \"\"\"a\"\"\"\"\ngpu_enabled = false\n",
                true,
            ),
            (
                "strength = strong\nnote = \"\"\"a\"\"\"\"\"\ngpu_enabled = false\n",
                true,
            ),
            (
                "strength = strong\nnote = '''a''''\ngpu_enabled = false\n",
                true,
            ),
            (
                "strength = strong\nnote = '''a'''''\ngpu_enabled = false\n",
                true,
            ),
            // The kind of the open string is carried: `"""` does not close `'''`.
            (
                "strength = strong\nnote = '''\n\"\"\"\ngpu_enabled = false\n'''\n",
                false,
            ),
            // A `#` line inside an open string is content, and can close it.
            (
                "strength = strong\nnote = '''\n# '''\ngpu_enabled = false\n",
                true,
            ),
            // A line-ending backslash keeps a multi-line basic string open.
            (
                "strength = strong\nnote = \"\"\"a \\\ngpu_enabled = false\n\"\"\"\n",
                false,
            ),
            // A backslash is not an escape in a literal string.
            (
                "strength = strong\np = 'C:\\' '''\ngpu_enabled = false\n'''\n",
                false,
            ),
            // Closed, then opened again on the same line.
            (
                "strength = strong\na = \"\"\"x\"\"\" b = '''\ngpu_enabled = false\n'''\n",
                false,
            ),
            // CRLF line endings: inside the string, then after it.
            (
                "strength = strong\r\nnote = \"\"\"\r\ngpu_enabled = false\r\n\"\"\"\r\n",
                false,
            ),
            (
                "strength = strong\r\nnote = \"\"\"\r\nx\r\n\"\"\"\r\ngpu_enabled = false\r\n",
                true,
            ),
            // Broken quotes: no panic, the GPU on.
            ("\"\\あ\n", false),
            ("strength = \"\n", false),
            ("\\\n", false),
            ("\"\"\"\"\"\"\n", false),
        ];
        for (text, off) in cases {
            assert!(text.parse::<toml::Table>().is_err(), "{text:?}");
            assert_eq!(gpu_off_in_invalid_file(text), off, "{text:?}");
        }
        // Not about TOML at all: nothing to read.
        for text in ["", "\u{feff}"] {
            assert!(!gpu_off_in_lines(text), "{text:?}");
            assert!(!gpu_off_in_invalid_file(text), "{text:?}");
        }
    }

    /// The fresh file that replaces an invalid one is the template with
    /// only the value changed: the key's comment lines stay.
    #[test]
    fn the_reset_file_is_the_template_with_the_gpu_off() {
        let template = default_text();
        let expected = template.replace("\ngpu_enabled = true\n", "\ngpu_enabled = false\n");
        assert_ne!(expected, template);
        for invalid in [
            "gpu_enabled = false\ncopy_timeout_ms = 1\n",
            "gpu_enabled = false\nstrength = strong\n",
        ] {
            assert_eq!(reset_text(invalid).expect("reset"), expected, "{invalid}");
        }
        for invalid in [
            "copy_timeout_ms = 1\n",
            "gpu_enabled = 0\nstrength = strong\n",
        ] {
            assert_eq!(reset_text(invalid).expect("reset"), template, "{invalid}");
        }
    }

    /// The config-problem text is the parse error, as before the key: the
    /// fallback changes only the GPU.
    #[test]
    fn the_problem_reported_for_an_invalid_file_is_unchanged() {
        let paths = temp_paths("gpu-problem-text");
        std::fs::create_dir_all(&paths.data_dir).expect("dir");
        std::fs::write(
            &paths.config_file,
            "gpu_enabled = false\ncopy_timeout_ms = 1\n",
        )
        .expect("write");

        let loaded = load_or_create(&paths).expect("load");
        let problem = loaded.problem.expect("problem").to_string();
        assert_eq!(
            problem,
            "copy_timeout_ms の値 1 が範囲外です。50 以上 5000 以下で指定してください。"
        );
        assert!(!loaded.config.models.gpu_enabled);
        cleanup(&paths);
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
