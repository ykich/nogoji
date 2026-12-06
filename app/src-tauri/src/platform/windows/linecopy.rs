//! Tells a line copy from a copy of a selection on Windows. The deciding
//! and parsing (the marks seen, VS Code's JSON flag in Chromium's custom
//! data, the size cap) are in `crate::linecopy`; this module keeps
//! Windows' marker table, the listing of the clipboard's formats and the
//! reading of a marker's bytes.
//!
//! Only format names and marker bytes are read; the clipboard text is
//! never logged or kept here. Format names are looked up by listing the
//! clipboard, never registered.

use windows::Win32::System::DataExchange::EnumClipboardFormats;

use super::clipboard::Open;
use super::clipformat::registered_name;
use super::clipsnap::read_bytes;
use crate::linecopy::{is_line_copy, Marker, MAX_MARKER_BYTES, VSCODE_EDITOR_DATA};

/// The clipboard formats that can mark a line copy, by exact name. VS
/// Code's own `vscode-editor-data` format is not seen on Windows (Chromium
/// packs it into the custom data); it is kept in case an Electron version
/// writes it as a format of its own.
const LINE_COPY_FORMATS: [(&str, Marker); 4] = [
    ("MSDEVLineSelect", Marker::Presence),
    (
        "VisualStudioEditorOperationsLineCutCopyClipboardTag",
        Marker::Presence,
    ),
    (
        "Chromium Web Custom MIME Data Format",
        Marker::ChromiumCustomData,
    ),
    (VSCODE_EDITOR_DATA, Marker::EditorJson),
];

/// Registered formats start here; the standard ones are below.
const FIRST_REGISTERED: u32 = 0xC000;

/// True when the open clipboard carries a line-copy marker.
pub(super) fn from_empty_selection(open: &Open) -> bool {
    let present = registered_formats(open);
    let number = |name: &str| {
        present
            .iter()
            .find(|(_, present)| present == name)
            .map(|(format, _)| *format)
    };
    is_line_copy(
        &LINE_COPY_FORMATS,
        |name| number(name).is_some(),
        |name| read_bytes(open, number(name)?, MAX_MARKER_BYTES),
    )
}

/// The registered formats on the open clipboard, with their names. A list
/// cut short by an error only leaves names out (not a line copy then).
fn registered_formats(_open: &Open) -> Vec<(u32, String)> {
    let mut formats = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open (`_open`); 0 ends the list.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            return formats;
        }
        if format >= FIRST_REGISTERED {
            formats.push((format, registered_name(format)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linecopy::test_data::{
        line_json, pickle, selection_json, unread, LINE_JSON, SELECTION_JSON,
    };

    const CUSTOM_DATA: &str = "Chromium Web Custom MIME Data Format";

    fn only(names: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |name| names.contains(&name)
    }

    fn is_windows_line_copy(
        present: impl Fn(&str) -> bool,
        read: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> bool {
        is_line_copy(&LINE_COPY_FORMATS, present, read)
    }

    #[test]
    fn sakura_marks_a_line_copy_by_presence() {
        assert!(is_windows_line_copy(only(&["MSDEVLineSelect"]), unread));
        assert!(is_windows_line_copy(
            only(&["VisualStudioEditorOperationsLineCutCopyClipboardTag"]),
            unread
        ));
        // Sakura's own text format is not a mark; nor is another case.
        assert!(!is_windows_line_copy(only(&["SAKURAClipW"]), unread));
        assert!(!is_windows_line_copy(only(&["msdevlineselect"]), unread));
    }

    #[test]
    fn vscode_marks_it_inside_chromium_custom_data() {
        let line = pickle(&[
            ("application/vnd.code.copymetadata", "{}"),
            (VSCODE_EDITOR_DATA, line_json()),
        ]);
        assert!(is_windows_line_copy(only(&[CUSTOM_DATA]), |_| Some(
            line.clone()
        )));
        let selection = pickle(&[(VSCODE_EDITOR_DATA, selection_json())]);
        assert!(!is_windows_line_copy(only(&[CUSTOM_DATA]), |_| Some(
            selection.clone()
        )));
    }

    #[test]
    fn vscode_editor_data_as_a_format_of_its_own_is_json() {
        let line = |name: &str| (name == VSCODE_EDITOR_DATA).then(|| LINE_JSON.to_vec());
        assert!(is_windows_line_copy(only(&[VSCODE_EDITOR_DATA]), line));
        // Read as JSON, not by presence: a selection's JSON is no mark.
        assert!(!is_windows_line_copy(only(&[VSCODE_EDITOR_DATA]), |_| {
            Some(SELECTION_JSON.to_vec())
        }));
    }

    /// The table as seen on Windows 11: a name added, dropped or given
    /// another kind shows here.
    #[test]
    fn the_table_holds_exactly_the_marks_seen() {
        assert_eq!(
            LINE_COPY_FORMATS,
            [
                ("MSDEVLineSelect", Marker::Presence),
                (
                    "VisualStudioEditorOperationsLineCutCopyClipboardTag",
                    Marker::Presence
                ),
                (CUSTOM_DATA, Marker::ChromiumCustomData),
                ("vscode-editor-data", Marker::EditorJson),
            ]
        );
    }
}
