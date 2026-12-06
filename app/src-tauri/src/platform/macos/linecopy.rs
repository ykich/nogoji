//! Tells a line copy from a copy of a selection on the macOS pasteboard.
//! The marks and their parsing are common code (see [`crate::linecopy`]);
//! this module keeps only the macOS type names and the pasteboard reading.
//! Only type names and a small flag are read; the clipboard text is never
//! logged or kept here.
//!
//! Must be called on the main thread like the rest of the pasteboard code
//! (see the table in [`super`]).

use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;

use crate::linecopy::{self as common, Marker, VSCODE_EDITOR_DATA};

/// The pasteboard types that can mark a line copy, matched by exact name.
///
/// Checked 2026-12: VS Code on macOS puts no web custom data on the
/// pasteboard after a line copy, so its line copy is not detected here.
/// The first two entries are kept in case a later version writes either:
/// Electron passes a custom `setData` type through Chromium, which on
/// macOS usually packs it into `org.chromium.web-custom-data` rather than
/// a type of its own name.
const LINE_COPY_TYPES: &[(&str, Marker)] = &[
    (VSCODE_EDITOR_DATA, Marker::EditorJson),
    ("org.chromium.web-custom-data", Marker::ChromiumCustomData),
    ("MSDEVLineSelect", Marker::Presence),
];

/// True when the pasteboard carries a line-copy marker.
pub fn from_empty_selection(pasteboard: &NSPasteboard) -> bool {
    let types: Vec<String> = pasteboard
        .types()
        .map(|types| types.iter().map(|name| name.to_string()).collect())
        .unwrap_or_default();
    is_line_copy(&types, |name| {
        pasteboard
            .dataForType(&NSString::from_str(name))
            .filter(|data| common::worth_reading(data.length()))
            .map(|data| data.to_vec())
    })
}

/// Decides from the type names on the pasteboard; `read` gives a type's
/// bytes and is called only for a candidate type that is there.
fn is_line_copy(types: &[String], read: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    common::is_line_copy(
        LINE_COPY_TYPES,
        |name| types.iter().any(|present| present == name),
        read,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linecopy::test_data::{
        line_json, pickle, selection_json, unread, LINE_JSON, SELECTION_JSON,
    };

    const CUSTOM_DATA: &str = "org.chromium.web-custom-data";

    fn types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_editor_data_type_is_read_only_when_present() {
        let line = |name: &str| (name == VSCODE_EDITOR_DATA).then(|| LINE_JSON.to_vec());
        assert!(is_line_copy(
            &types(&["public.utf8-plain-text", VSCODE_EDITOR_DATA]),
            line
        ));
        let selection = |_: &str| Some(SELECTION_JSON.to_vec());
        assert!(!is_line_copy(&types(&[VSCODE_EDITOR_DATA]), selection));
        assert!(!is_line_copy(&types(&["public.utf8-plain-text"]), unread));
        assert!(!is_line_copy(&[], unread));
    }

    #[test]
    fn a_presence_marker_needs_no_data() {
        assert!(is_line_copy(&types(&["MSDEVLineSelect"]), unread));
        // Exact names only.
        assert!(!is_line_copy(&types(&["msdevlineselect"]), unread));
        assert!(!is_line_copy(&types(&["vscode-editor-data-x"]), unread));
    }

    #[test]
    fn chromium_custom_data_carries_the_vscode_json() {
        let present = types(&[CUSTOM_DATA]);
        let line = pickle(&[("text/x-other", "a"), (VSCODE_EDITOR_DATA, line_json())]);
        assert!(is_line_copy(&present, |_| Some(line.clone())));
        let selection = pickle(&[(VSCODE_EDITOR_DATA, selection_json())]);
        assert!(!is_line_copy(&present, |_| Some(selection.clone())));
    }

    /// The Windows-only format names are not looked for on the pasteboard.
    #[test]
    fn windows_format_names_are_not_marks_here() {
        assert!(!is_line_copy(
            &types(&["VisualStudioEditorOperationsLineCutCopyClipboardTag"]),
            unread
        ));
        assert!(!is_line_copy(
            &types(&["Chromium Web Custom MIME Data Format"]),
            unread
        ));
    }
}
