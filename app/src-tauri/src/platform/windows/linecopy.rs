//! Tells a line copy from a copy of a selection. With nothing selected,
//! some editors copy the whole current line on Ctrl+C and mark the
//! clipboard as such. Seen on Windows 11 (2026-12):
//!
//! - Sakura Editor: the formats `MSDEVLineSelect` and
//!   `VisualStudioEditorOperationsLineCutCopyClipboardTag` (1 byte each;
//!   being there is the mark), as Visual Studio writes them.
//! - VS Code (`editor.emptySelectionClipboard`, on by default):
//!   `Chromium Web Custom MIME Data Format`, a Chromium pickle whose
//!   `vscode-editor-data` entry is JSON with `"isFromEmptySelection": true`.
//!
//! Only format names, those flags and the JSON flag are read; the
//! clipboard text is never logged or kept here. Format names are looked
//! up by listing the clipboard, never registered.
//!
//! Known limit: a web page can put the same `vscode-editor-data` entry
//! into its own copy (`DataTransfer.setData`), and Monaco-based web
//! editors do so for real. Such a copy is then taken as a line copy, and
//! the whole focused field is proofread instead of the selection. That
//! field is the page's own, and the page already chose the copied text,
//! so nothing outside it is reached; the user still sees the result
//! before it is pasted.
//!
//! The parsing mirrors `platform/macos/linecopy.rs` (plain Rust there
//! too), stricter on the JSON (an object whose key is `true`) and on
//! trailing NULs; the shared part is to move to common code.

use windows::Win32::System::DataExchange::EnumClipboardFormats;

use super::clipboard::Open;
use super::clipformat::registered_name;
use super::clipsnap::read_bytes;

/// How a marker format says "this copy is a whole line, not a selection".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// The format being there is the mark.
    Presence,
    /// UTF-8 JSON with `"isFromEmptySelection": true` (VS Code).
    EditorJson,
    /// Chromium's web custom data: a pickle of UTF-16 (type, value) pairs,
    /// with VS Code's JSON as the value of [`VSCODE_EDITOR_DATA`].
    ChromiumCustomData,
}

/// The type VS Code puts its editor metadata under (`DataTransfer.setData`).
const VSCODE_EDITOR_DATA: &str = "vscode-editor-data";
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
/// Largest marker data read. VS Code's is under 1 KiB, but Chromium's
/// custom data also holds what web pages put there; past this it is not
/// read (and not taken as a line copy).
const MAX_MARKER_BYTES: usize = 1 << 20;
/// Chromium's pickle aligns every field to 4 bytes.
const PICKLE_ALIGN: usize = 4;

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

/// Decides from the formats present (`present`); `read` gives a format's
/// bytes and is called only for a marker format that is there.
fn is_line_copy(present: impl Fn(&str) -> bool, read: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    LINE_COPY_FORMATS
        .iter()
        .any(|(name, marker)| present(name) && marks_line_copy(*marker, || read(name)))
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

/// The one field of VS Code's editor metadata that matters here.
const EMPTY_SELECTION_KEY: &str = "isFromEmptySelection";

/// True only for a well-formed JSON object whose `isFromEmptySelection`
/// is `true` (trailing NULs, as a rounded-up memory block has, are
/// ignored). An array such as `[true]` is not that.
fn editor_json_says_line_copy(bytes: &[u8]) -> bool {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |at| at + 1);
    serde_json::from_slice::<serde_json::Value>(&bytes[..end]).is_ok_and(|json| {
        json.as_object()
            .and_then(|object| object.get(EMPTY_SELECTION_KEY))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    })
}

/// The value stored under `key` in Chromium's web custom data (a u32
/// payload size, a u32 pair count, then each type and value as a u32
/// UTF-16 length and its code units, padded to 4 bytes). `None` when the
/// bytes are not in that shape or `key` is absent.
fn custom_data_value(bytes: &[u8], key: &str) -> Option<String> {
    let mut reader = PickleReader::new(bytes)?;
    let pairs = reader.u32()?;
    for _ in 0..pairs {
        let name = reader.string16_bytes()?;
        let value = reader.string16_bytes()?;
        if code_units(name).eq(key.encode_utf16()) {
            return String::from_utf16(&code_units(value).collect::<Vec<u16>>()).ok();
        }
    }
    None
}

fn code_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
}

struct PickleReader<'a> {
    payload: &'a [u8],
}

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

    /// One UTF-16 string's raw bytes, not decoded. Padding missing after
    /// the last string is not an error.
    fn string16_bytes(&mut self) -> Option<&'a [u8]> {
        let units = usize::try_from(self.u32()?).ok()?;
        let len = units.checked_mul(2)?;
        let padded = len.checked_next_multiple_of(PICKLE_ALIGN)?;
        let bytes = self.payload.get(..len)?;
        self.payload = self.payload.get(padded..).unwrap_or(&[]);
        Some(bytes)
    }
}

fn split_u32(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (head, rest) = bytes.split_first_chunk::<4>()?;
    Some((u32::from_le_bytes(*head), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout seen from VS Code on this PC; the id is made up.
    const LINE_JSON: &[u8] = br#"{"version":1,"id":"00000000-0000-0000-0000-000000000000","isFromEmptySelection":true,"isBlock":false,"multicursorText":null,"mode":null}"#;
    const SELECTION_JSON: &[u8] = br#"{"version":1,"isFromEmptySelection":false}"#;
    const CUSTOM_DATA: &str = "Chromium Web Custom MIME Data Format";

    fn pickle(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut payload = (pairs.len() as u32).to_le_bytes().to_vec();
        for text in pairs.iter().flat_map(|(name, value)| [*name, *value]) {
            let units: Vec<u16> = text.encode_utf16().collect();
            payload.extend((units.len() as u32).to_le_bytes());
            payload.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            while !payload.len().is_multiple_of(PICKLE_ALIGN) {
                payload.push(0);
            }
        }
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend(payload);
        bytes
    }

    fn only(names: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |name| names.contains(&name)
    }

    #[test]
    fn sakura_marks_a_line_copy_by_presence() {
        let unread = |name: &str| -> Option<Vec<u8>> { panic!("read {name}") };
        assert!(is_line_copy(only(&["MSDEVLineSelect"]), unread));
        assert!(is_line_copy(
            only(&["VisualStudioEditorOperationsLineCutCopyClipboardTag"]),
            unread
        ));
        assert!(!is_line_copy(only(&["SAKURAClipW"]), unread));
    }

    #[test]
    fn vscode_marks_it_inside_chromium_custom_data() {
        let json = std::str::from_utf8(LINE_JSON).unwrap();
        let line = pickle(&[
            ("application/vnd.code.copymetadata", "{}"),
            (VSCODE_EDITOR_DATA, json),
        ]);
        assert!(is_line_copy(only(&[CUSTOM_DATA]), |_| Some(line.clone())));
        let selection = pickle(&[(
            VSCODE_EDITOR_DATA,
            std::str::from_utf8(SELECTION_JSON).unwrap(),
        )]);
        assert!(!is_line_copy(only(&[CUSTOM_DATA]), |_| Some(
            selection.clone()
        )));
        // A web page's custom data without VS Code's entry.
        let page = pickle(&[("text/x-page", "a")]);
        assert!(!is_line_copy(only(&[CUSTOM_DATA]), |_| Some(page.clone())));
        // Too big or unreadable: not a line copy.
        assert!(!is_line_copy(only(&[CUSTOM_DATA]), |_| None));
    }

    #[test]
    fn the_json_flag_must_be_true() {
        assert!(editor_json_says_line_copy(LINE_JSON));
        assert!(!editor_json_says_line_copy(SELECTION_JSON));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":"yes"}"#
        ));
        assert!(!editor_json_says_line_copy(b"not json"));
        assert!(!editor_json_says_line_copy(b"[true]"));
        assert!(!editor_json_says_line_copy(b"{}"));
        assert!(!editor_json_says_line_copy(b""));
        assert!(!editor_json_says_line_copy(b"\0\0"));
        let mut with_nuls = LINE_JSON.to_vec();
        with_nuls.extend([0, 0, 0]);
        assert!(editor_json_says_line_copy(&with_nuls));
    }

    #[test]
    fn names_match_exactly_and_data_is_read_only_when_present() {
        let unread = |name: &str| -> Option<Vec<u8>> { panic!("read {name}") };
        assert!(!is_line_copy(only(&["msdevlineselect"]), unread));
        assert!(!is_line_copy(only(&["vscode-editor-data-x"]), unread));
        assert!(!is_line_copy(only(&[]), unread));
        let line = |name: &str| (name == VSCODE_EDITOR_DATA).then(|| LINE_JSON.to_vec());
        assert!(is_line_copy(only(&[VSCODE_EDITOR_DATA]), line));
    }

    #[test]
    fn a_short_or_lying_pickle_gives_nothing() {
        assert_eq!(custom_data_value(&[], VSCODE_EDITOR_DATA), None);
        let mut lying = pickle(&[(VSCODE_EDITOR_DATA, "x")]);
        lying[0] = 0xFF;
        assert_eq!(custom_data_value(&lying, VSCODE_EDITOR_DATA), None);
        let json = std::str::from_utf8(LINE_JSON).unwrap();
        let whole = pickle(&[(VSCODE_EDITOR_DATA, json)]);
        for cut in [3, 4, 8, 12, whole.len() - 1] {
            let mut short = whole[..cut].to_vec();
            // The header claims only what is left, so the cut is inside.
            if let Some(size) = short.get_mut(..4) {
                let left = u32::try_from(cut.saturating_sub(4)).unwrap();
                size.copy_from_slice(&left.to_le_bytes());
            }
            assert_eq!(custom_data_value(&short, VSCODE_EDITOR_DATA), None, "{cut}");
        }
        // A pair count far beyond the data ends at the data's end.
        let mut many = pickle(&[("text/x-page", "a")]);
        many[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(custom_data_value(&many, VSCODE_EDITOR_DATA), None);
    }

    #[test]
    fn a_bad_entry_elsewhere_or_missing_last_padding_does_not_hide_the_key() {
        // A lone surrogate: not valid UTF-16, skipped undecoded.
        let mut payload = 2u32.to_le_bytes().to_vec();
        for units in [vec![0xD800u16], vec![0xD800]] {
            payload.extend(1u32.to_le_bytes());
            payload.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            payload.extend([0, 0]);
        }
        let key: Vec<u16> = VSCODE_EDITOR_DATA.encode_utf16().collect();
        payload.extend((key.len() as u32).to_le_bytes());
        payload.extend(key.iter().flat_map(|unit| unit.to_le_bytes()));
        // "abc" is 6 bytes; its 2 bytes of padding are left out.
        payload.extend(3u32.to_le_bytes());
        payload.extend("abc".encode_utf16().flat_map(u16::to_le_bytes));
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend(payload);
        assert_eq!(
            custom_data_value(&bytes, VSCODE_EDITOR_DATA).as_deref(),
            Some("abc")
        );
    }
}
