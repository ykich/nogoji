//! Tells a line copy from a copy of a selection. With nothing selected,
//! some editors copy the whole current line on Cmd+C (VS Code's
//! `editor.emptySelectionClipboard`, on by default) and mark the clipboard
//! as such. Only type names and a small flag are read; the clipboard text
//! is never logged or kept here.
//!
//! Must be called on the main thread like the rest of the pasteboard code
//! (see the table in [`super`]); the parsing below is plain Rust.

use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;
use serde::Deserialize;

/// How a marker type says "this copy is a whole line, not a selection".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// The type being there is the mark (Visual Studio's `MSDEVLineSelect`).
    Presence,
    /// UTF-8 JSON with `"isFromEmptySelection": true` (VS Code).
    EditorJson,
    /// Chromium's web custom data: a pickle of UTF-16 (type, value) pairs,
    /// with VS Code's JSON as the value of [`VSCODE_EDITOR_DATA`].
    ChromiumCustomData,
}

/// The type VS Code puts its editor metadata under (`DataTransfer.setData`).
const VSCODE_EDITOR_DATA: &str = "vscode-editor-data";

/// The pasteboard types that can mark a line copy, matched by exact name.
///
/// TODO(confirm): the name VS Code's marker really has on the macOS
/// pasteboard is not known yet; dump the types after a line copy in VS Code
/// and keep only what is there. Electron passes a custom `setData` type
/// through Chromium, which on macOS usually packs it into
/// `org.chromium.web-custom-data` rather than a type of its own name.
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
            .map(|data| data.to_vec())
    })
}

/// Decides from the type names on the pasteboard; `read` gives a type's
/// bytes and is called only for a candidate type that is there.
fn is_line_copy(types: &[String], read: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    LINE_COPY_TYPES.iter().any(|(name, marker)| {
        types.iter().any(|present| present == name) && marks_line_copy(*marker, || read(name))
    })
}

fn marks_line_copy(marker: Marker, read: impl FnOnce() -> Option<Vec<u8>>) -> bool {
    match marker {
        Marker::Presence => true,
        Marker::EditorJson => read().is_some_and(|bytes| editor_json_says_line_copy(&bytes)),
        Marker::ChromiumCustomData => read()
            .and_then(|bytes| custom_data_value(&bytes, VSCODE_EDITOR_DATA))
            .is_some_and(|json| editor_json_says_line_copy(json.as_bytes())),
    }
}

/// The one field of VS Code's editor metadata that matters here; the
/// others are ignored.
#[derive(Deserialize)]
struct EditorData {
    #[serde(rename = "isFromEmptySelection", default)]
    is_from_empty_selection: bool,
}

/// True only for well-formed JSON whose `isFromEmptySelection` is `true`.
fn editor_json_says_line_copy(bytes: &[u8]) -> bool {
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    serde_json::from_slice::<EditorData>(trimmed).is_ok_and(|data| data.is_from_empty_selection)
}

/// The value stored under `key` in Chromium's web custom data (a
/// `base::Pickle`: a u32 payload size, a u32 pair count, then each type and
/// value as a u32 UTF-16 length and its code units, padded to 4 bytes).
/// `None` when the bytes are not in that shape or `key` is absent.
fn custom_data_value(bytes: &[u8], key: &str) -> Option<String> {
    let mut reader = PickleReader::new(bytes)?;
    let pairs = reader.u32()?;
    for _ in 0..pairs {
        let name = reader.string16()?;
        let value = reader.string16()?;
        if name == key {
            return Some(value);
        }
    }
    None
}

/// Reads a `base::Pickle` payload, little-endian (every Mac nogoji runs on).
struct PickleReader<'a> {
    payload: &'a [u8],
}

const PICKLE_ALIGN: usize = 4;

impl<'a> PickleReader<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let (size, rest) = split_u32(bytes)?;
        let payload = rest.get(..usize::try_from(size).ok()?)?;
        Some(Self { payload })
    }

    fn u32(&mut self) -> Option<u32> {
        let (value, rest) = split_u32(self.payload)?;
        self.payload = rest;
        Some(value)
    }

    fn string16(&mut self) -> Option<String> {
        let units = usize::try_from(self.u32()?).ok()?;
        let len = units.checked_mul(2)?;
        let padded = len.checked_next_multiple_of(PICKLE_ALIGN)?;
        let bytes = self.payload.get(..len)?;
        self.payload = self.payload.get(padded..)?;
        let code_units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16(&code_units).ok()
    }
}

fn split_u32(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (head, rest) = bytes.split_first_chunk::<4>()?;
    Some((u32::from_le_bytes(*head), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE_JSON: &[u8] =
        br#"{"version":1,"isFromEmptySelection":true,"multicursorText":null,"mode":"plaintext"}"#;
    const SELECTION_JSON: &[u8] =
        br#"{"version":1,"isFromEmptySelection":false,"multicursorText":null,"mode":"plaintext"}"#;

    fn types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// Builds Chromium web custom data the way `base::Pickle` writes it.
    fn pickle(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
        for text in pairs.iter().flat_map(|(name, value)| [*name, *value]) {
            let units: Vec<u16> = text.encode_utf16().collect();
            payload.extend_from_slice(&(units.len() as u32).to_le_bytes());
            payload.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            while payload.len() % PICKLE_ALIGN != 0 {
                payload.push(0);
            }
        }
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend(payload);
        bytes
    }

    #[test]
    fn vscode_json_marks_a_line_copy_only_when_the_flag_is_true() {
        assert!(editor_json_says_line_copy(LINE_JSON));
        assert!(!editor_json_says_line_copy(SELECTION_JSON));
        assert!(!editor_json_says_line_copy(br#"{"version":1}"#));
        assert!(!editor_json_says_line_copy(b"not json"));
        assert!(!editor_json_says_line_copy(b""));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":"yes"}"#
        ));
        // A trailing NUL, as some writers add, is not a reason to miss it.
        let mut with_nul = LINE_JSON.to_vec();
        with_nul.push(0);
        assert!(editor_json_says_line_copy(&with_nul));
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
        let unread = |name: &str| -> Option<Vec<u8>> { panic!("read {name}") };
        assert!(!is_line_copy(&types(&["public.utf8-plain-text"]), unread));
        assert!(!is_line_copy(&[], unread));
    }

    #[test]
    fn a_presence_marker_needs_no_data() {
        let none = |_: &str| None;
        assert!(is_line_copy(&types(&["MSDEVLineSelect"]), none));
        // Exact names only.
        assert!(!is_line_copy(&types(&["msdevlineselect"]), none));
        assert!(!is_line_copy(&types(&["vscode-editor-data-x"]), none));
    }

    #[test]
    fn chromium_custom_data_carries_the_vscode_json() {
        let json = std::str::from_utf8(LINE_JSON).unwrap();
        let data = pickle(&[("text/x-other", "a"), (VSCODE_EDITOR_DATA, json)]);
        assert_eq!(
            custom_data_value(&data, VSCODE_EDITOR_DATA).as_deref(),
            Some(json)
        );
        assert_eq!(custom_data_value(&data, "missing"), None);
        let present = types(&["org.chromium.web-custom-data"]);
        assert!(is_line_copy(&present, |_| Some(data.clone())));
        let selection = pickle(&[(
            VSCODE_EDITOR_DATA,
            std::str::from_utf8(SELECTION_JSON).unwrap(),
        )]);
        assert!(!is_line_copy(&present, |_| Some(selection.clone())));
    }

    #[test]
    fn broken_custom_data_is_not_a_line_copy() {
        let json = std::str::from_utf8(LINE_JSON).unwrap();
        let data = pickle(&[(VSCODE_EDITOR_DATA, json)]);
        for cut in [0, 3, 4, 8, 12, data.len() - 1] {
            assert_eq!(
                custom_data_value(&data[..cut], VSCODE_EDITOR_DATA),
                None,
                "cut={cut}"
            );
        }
        // A pair count far beyond the bytes ends at the end of the data.
        let mut huge = 8u32.to_le_bytes().to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(custom_data_value(&huge, VSCODE_EDITOR_DATA), None);
    }
}
