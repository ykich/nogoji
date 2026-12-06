//! Tells a line copy from a copy of a selection. With nothing selected,
//! some editors copy the whole current line on Cmd/Ctrl+C and mark the
//! clipboard as such. Each OS module keeps only its table of marker names
//! and the reading of its own clipboard; the deciding and parsing here is
//! plain Rust with no OS calls.
//!
//! Marks seen so far:
//!
//! - Sakura Editor on Windows 11 (2026-12): the formats `MSDEVLineSelect`
//!   and `VisualStudioEditorOperationsLineCutCopyClipboardTag` (1 byte
//!   each; being there is the mark), as Visual Studio writes them.
//! - VS Code (`editor.emptySelectionClipboard`, on by default) on Windows 11
//!   (2026-12): `Chromium Web Custom MIME Data Format`, a Chromium pickle
//!   whose `vscode-editor-data` entry is JSON with
//!   `"isFromEmptySelection": true`.
//! - VS Code on macOS (checked 2026-12) puts no web custom data on the
//!   pasteboard, so a VS Code line copy cannot be detected on macOS.
//!
//! Only marker names, their bytes and the JSON flag are read; the clipboard
//! text is never logged or kept here.
//!
//! Known limit: a web page can put the same `vscode-editor-data` entry
//! into its own copy (`DataTransfer.setData`), and Monaco-based web
//! editors do so for real. Such a copy is then taken as a line copy, and
//! the whole focused field is proofread instead of the selection. That
//! field is the page's own, and the page already chose the copied text,
//! so nothing outside it is reached; the user still sees the result
//! before it is pasted.

// The Windows `linecopy` still carries its own copy of this parsing, so a
// non-test Windows build uses nothing here yet. Switching it to this module
// removes this line.
#![cfg_attr(windows, allow(dead_code))]

use serde::Deserialize;

/// How a marker says "this copy is a whole line, not a selection".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marker {
    /// The marker being there is the mark (Visual Studio's `MSDEVLineSelect`).
    Presence,
    /// UTF-8 JSON with `"isFromEmptySelection": true` (VS Code).
    EditorJson,
    /// Chromium's web custom data: a pickle of UTF-16 (type, value) pairs,
    /// with VS Code's JSON as the value of [`VSCODE_EDITOR_DATA`].
    ChromiumCustomData,
}

/// The type VS Code puts its editor metadata under (`DataTransfer.setData`).
pub(crate) const VSCODE_EDITOR_DATA: &str = "vscode-editor-data";

/// Largest marker data read. VS Code's JSON is under 1 KiB, but Chromium's
/// custom data also holds what web pages put there; past this it is not
/// copied or parsed (and not taken as a line copy).
pub(crate) const MAX_MARKER_BYTES: usize = 1 << 20;

/// Chromium's pickle aligns every field to 4 bytes.
const PICKLE_ALIGN: usize = 4;

/// Whether marker data of `len` bytes is small enough to read. An OS
/// reader checks this before copying the data out of the clipboard.
pub(crate) fn worth_reading(len: usize) -> bool {
    len <= MAX_MARKER_BYTES
}

/// True when the clipboard carries a line-copy marker. `table` is the OS's
/// marker names, matched exactly; `present` says whether a name is on the
/// clipboard; `read` gives its bytes and is called only for a name in
/// `table` that is present and whose marker needs data. Data over
/// [`MAX_MARKER_BYTES`] is not a mark.
pub(crate) fn is_line_copy(
    table: &[(&str, Marker)],
    present: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<Vec<u8>>,
) -> bool {
    table
        .iter()
        .any(|(name, marker)| present(name) && marks_line_copy(*marker, || read(name)))
}

fn marks_line_copy(marker: Marker, read: impl FnOnce() -> Option<Vec<u8>>) -> bool {
    let read = || read().filter(|bytes| worth_reading(bytes.len()));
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

/// The same field, typed. Parsing into this refuses a repeated
/// `isFromEmptySelection`, which `serde_json::Value` would let through (it
/// keeps the last one). Other fields are ignored, repeated or not.
#[derive(Deserialize)]
struct EditorData {
    #[serde(rename = "isFromEmptySelection", default)]
    is_from_empty_selection: bool,
}

/// True only for a well-formed JSON object whose `isFromEmptySelection` is
/// `true` and appears once. Trailing NULs, as a rounded-up memory block
/// has, are ignored. An array such as `[true]` is not that.
fn editor_json_says_line_copy(bytes: &[u8]) -> bool {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |at| at + 1);
    let json = &bytes[..end];
    object_flag_is_true(json)
        && serde_json::from_slice::<EditorData>(json).is_ok_and(|data| data.is_from_empty_selection)
}

/// The object check: a derived struct alone would also take an array.
fn object_flag_is_true(json: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(json).is_ok_and(|value| {
        value
            .as_object()
            .and_then(|object| object.get(EMPTY_SELECTION_KEY))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    })
}

/// The value stored under `key` in Chromium's web custom data (a
/// `base::Pickle`: a u32 payload size, a u32 pair count, then each type and
/// value as a u32 UTF-16 length and its code units, padded to 4 bytes).
/// `None` when the bytes are not in that shape or `key` is absent. Names
/// are compared as UTF-16 code units and other values are skipped
/// undecoded, so one bad entry elsewhere does not hide the key.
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

/// UTF-16LE bytes (always an even count here) as code units.
fn code_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
}

/// Reads a `base::Pickle` payload, little-endian (every Mac and Windows PC
/// nogoji runs on).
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

/// Made-up marker data for the tests here and in the OS modules.
#[cfg(test)]
pub(crate) mod test_data {
    use super::PICKLE_ALIGN;

    /// The layout seen from VS Code on Windows; the id is made up.
    pub(crate) const LINE_JSON: &[u8] = br#"{"version":1,"id":"00000000-0000-0000-0000-000000000000","isFromEmptySelection":true,"isBlock":false,"multicursorText":null,"mode":null}"#;
    pub(crate) const SELECTION_JSON: &[u8] =
        br#"{"version":1,"isFromEmptySelection":false,"multicursorText":null,"mode":"plaintext"}"#;

    pub(crate) fn line_json() -> &'static str {
        std::str::from_utf8(LINE_JSON).unwrap()
    }

    pub(crate) fn selection_json() -> &'static str {
        std::str::from_utf8(SELECTION_JSON).unwrap()
    }

    /// Builds Chromium web custom data the way `base::Pickle` writes it.
    pub(crate) fn pickle(pairs: &[(&str, &str)]) -> Vec<u8> {
        let units: Vec<Vec<u16>> = pairs
            .iter()
            .flat_map(|(name, value)| [*name, *value])
            .map(utf16)
            .collect();
        pickle_units(&units, true)
    }

    /// Strings as raw code units (so a broken one can be built), name and
    /// value in turn; `pad_last` false leaves the last one unpadded.
    pub(crate) fn pickle_units(strings: &[Vec<u16>], pad_last: bool) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&((strings.len() / 2) as u32).to_le_bytes());
        for (index, units) in strings.iter().enumerate() {
            payload.extend_from_slice(&(units.len() as u32).to_le_bytes());
            payload.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            let last = index + 1 == strings.len();
            while !payload.len().is_multiple_of(PICKLE_ALIGN) && (pad_last || !last) {
                payload.push(0);
            }
        }
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend(payload);
        bytes
    }

    pub(crate) fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A reader for tests where no marker data may be read.
    pub(crate) fn unread(name: &str) -> Option<Vec<u8>> {
        panic!("read {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::test_data::*;
    use super::*;

    /// A made-up table with one name per marker kind.
    const TABLE: &[(&str, Marker)] = &[
        ("x-line-tag", Marker::Presence),
        ("x-editor-json", Marker::EditorJson),
        ("x-custom-data", Marker::ChromiumCustomData),
    ];

    fn only(names: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |name| names.contains(&name)
    }

    fn with_nuls(json: &[u8], count: usize) -> Vec<u8> {
        let mut bytes = json.to_vec();
        bytes.extend(std::iter::repeat_n(0, count));
        bytes
    }

    // --- Deciding from the table ---

    #[test]
    fn a_presence_marker_needs_no_data() {
        assert!(is_line_copy(TABLE, only(&["x-line-tag"]), unread));
        assert!(is_line_copy(TABLE, only(&["x-line-tag"]), |_| None));
    }

    #[test]
    fn names_match_exactly_and_data_is_read_only_when_present() {
        assert!(!is_line_copy(TABLE, only(&["X-LINE-TAG"]), unread));
        assert!(!is_line_copy(TABLE, only(&["x-editor-json-x"]), unread));
        assert!(!is_line_copy(TABLE, only(&["text/plain"]), unread));
        assert!(!is_line_copy(TABLE, only(&[]), unread));
        assert!(!is_line_copy(&[], |_| true, unread));
        let line = |name: &str| (name == "x-editor-json").then(|| LINE_JSON.to_vec());
        assert!(is_line_copy(
            TABLE,
            only(&["text/plain", "x-editor-json"]),
            line
        ));
        let selection = |_: &str| Some(SELECTION_JSON.to_vec());
        assert!(!is_line_copy(TABLE, only(&["x-editor-json"]), selection));
    }

    #[test]
    fn chromium_custom_data_carries_the_vscode_json() {
        let present = only(&["x-custom-data"]);
        let line = pickle(&[
            ("application/vnd.code.copymetadata", "{}"),
            (VSCODE_EDITOR_DATA, line_json()),
        ]);
        assert!(is_line_copy(TABLE, &present, |_| Some(line.clone())));
        let selection = pickle(&[(VSCODE_EDITOR_DATA, selection_json())]);
        assert!(!is_line_copy(TABLE, &present, |_| Some(selection.clone())));
        // A web page's custom data without VS Code's entry.
        let page = pickle(&[("text/x-page", "a")]);
        assert!(!is_line_copy(TABLE, &present, |_| Some(page.clone())));
        // Too big for the OS reader, or unreadable: not a line copy.
        assert!(!is_line_copy(TABLE, &present, |_| None));
    }

    #[test]
    fn only_marker_data_up_to_the_cap_is_read() {
        assert!(worth_reading(0));
        assert!(worth_reading(MAX_MARKER_BYTES));
        assert!(!worth_reading(MAX_MARKER_BYTES + 1));
    }

    /// Both OS files left the cap to their readers alone; the cap now also
    /// holds for data a reader hands over.
    #[test]
    fn data_over_the_cap_is_not_a_mark_even_if_a_reader_hands_it_over() {
        let at_cap = |_: &str| {
            let mut bytes = LINE_JSON.to_vec();
            bytes.resize(MAX_MARKER_BYTES, b' ');
            Some(bytes)
        };
        assert!(is_line_copy(TABLE, only(&["x-editor-json"]), at_cap));
        let over_cap = |_: &str| {
            let mut bytes = LINE_JSON.to_vec();
            bytes.resize(MAX_MARKER_BYTES + 1, b' ');
            Some(bytes)
        };
        assert!(!is_line_copy(TABLE, only(&["x-editor-json"]), over_cap));
    }

    // --- The JSON flag ---

    #[test]
    fn the_json_flag_must_be_true() {
        assert!(editor_json_says_line_copy(LINE_JSON));
        assert!(editor_json_says_line_copy(
            br#"{"isFromEmptySelection":true}"#
        ));
        assert!(!editor_json_says_line_copy(SELECTION_JSON));
        assert!(!editor_json_says_line_copy(br#"{"version":1}"#));
        assert!(!editor_json_says_line_copy(b"{}"));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":"yes"}"#
        ));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":1}"#
        ));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":null}"#
        ));
        assert!(!editor_json_says_line_copy(b"true"));
        assert!(!editor_json_says_line_copy(b"not json"));
        assert!(!editor_json_says_line_copy(b""));
        assert!(!editor_json_says_line_copy(b"\0\0"));
    }

    #[test]
    fn a_trailing_nul_is_not_a_reason_to_miss_it() {
        assert!(editor_json_says_line_copy(&with_nuls(LINE_JSON, 1)));
        assert!(!editor_json_says_line_copy(&with_nuls(SELECTION_JSON, 1)));
    }

    /// Resolved toward Windows: a rounded-up memory block ends in several
    /// NULs, and the macOS rule stripped only one.
    #[test]
    fn several_trailing_nuls_are_ignored_too() {
        assert!(editor_json_says_line_copy(&with_nuls(LINE_JSON, 3)));
        assert!(!editor_json_says_line_copy(&with_nuls(SELECTION_JSON, 3)));
        // A NUL inside the JSON is still broken JSON.
        let mut inside = with_nuls(LINE_JSON, 1);
        inside.extend_from_slice(b" ");
        assert!(!editor_json_says_line_copy(&inside));
    }

    /// Resolved toward Windows: the macOS struct also took a JSON array
    /// (serde fills struct fields from a sequence in order).
    #[test]
    fn the_json_must_be_an_object() {
        assert!(!editor_json_says_line_copy(b"[true]"));
        assert!(!editor_json_says_line_copy(b"[true, 1]"));
    }

    /// Resolved toward macOS: `serde_json::Value` keeps the last of a
    /// repeated key, so the Windows rule took this; the macOS struct refused
    /// a repeated field.
    #[test]
    fn a_repeated_flag_is_not_a_mark() {
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":false,"isFromEmptySelection":true}"#
        ));
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":true,"isFromEmptySelection":true}"#
        ));
        // Only the flag is checked for repeats; another field may repeat.
        assert!(editor_json_says_line_copy(
            br#"{"isFromEmptySelection":true,"mode":1,"mode":2}"#
        ));
    }

    /// Each marker kind reads its own shape: VS Code's JSON under a pickle
    /// name, or a pickle under a JSON name, is not a mark.
    #[test]
    fn a_marker_given_the_other_shape_is_not_a_mark() {
        let wrapped = pickle(&[(VSCODE_EDITOR_DATA, line_json())]);
        assert!(!is_line_copy(TABLE, only(&["x-editor-json"]), |_| Some(
            wrapped.clone()
        )));
        assert!(!is_line_copy(TABLE, only(&["x-custom-data"]), |_| Some(
            LINE_JSON.to_vec()
        )));
    }

    /// Resolved toward Windows: the macOS struct skipped other values
    /// without building them, so a number out of range passed there.
    #[test]
    fn a_number_out_of_range_elsewhere_is_broken_json() {
        assert!(!editor_json_says_line_copy(
            br#"{"isFromEmptySelection":true,"x":1e999}"#
        ));
    }

    // --- Chromium's pickle ---

    #[test]
    fn the_key_is_found_among_other_entries() {
        let data = pickle(&[("text/x-other", "a"), (VSCODE_EDITOR_DATA, line_json())]);
        assert_eq!(
            custom_data_value(&data, VSCODE_EDITOR_DATA).as_deref(),
            Some(line_json())
        );
        assert_eq!(custom_data_value(&data, "missing"), None);
    }

    #[test]
    fn a_bad_entry_elsewhere_does_not_hide_the_key() {
        // A lone surrogate is not valid UTF-16; it is skipped undecoded.
        let broken = vec![0xD800];
        let strings = [
            broken.clone(),
            broken,
            utf16(VSCODE_EDITOR_DATA),
            utf16(line_json()),
        ];
        let data = pickle_units(&strings, true);
        assert_eq!(
            custom_data_value(&data, VSCODE_EDITOR_DATA).as_deref(),
            Some(line_json())
        );
    }

    #[test]
    fn a_broken_value_under_the_key_gives_nothing() {
        let strings = [utf16(VSCODE_EDITOR_DATA), vec![0xD800]];
        let data = pickle_units(&strings, true);
        assert_eq!(custom_data_value(&data, VSCODE_EDITOR_DATA), None);
    }

    #[test]
    fn missing_padding_after_the_last_string_is_accepted() {
        // "abc" is 6 bytes; its 2 bytes of padding are left out.
        let strings = [utf16(VSCODE_EDITOR_DATA), utf16("abc")];
        let data = pickle_units(&strings, false);
        assert_eq!(
            custom_data_value(&data, VSCODE_EDITOR_DATA).as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn data_cut_short_gives_nothing() {
        // Unpadded, so the last cut is inside the value, not its padding.
        let strings = [utf16(VSCODE_EDITOR_DATA), utf16(line_json())];
        let whole = pickle_units(&strings, false);
        for cut in [0, 3, 4, 8, 12, whole.len() - 1] {
            // The header claims more than is left.
            let short = &whole[..cut];
            assert_eq!(
                custom_data_value(short, VSCODE_EDITOR_DATA),
                None,
                "cut={cut}"
            );
            // The header claims only what is left, so the cut is inside.
            let mut inside = short.to_vec();
            if let Some(size) = inside.get_mut(..4) {
                let left = u32::try_from(cut.saturating_sub(4)).unwrap();
                size.copy_from_slice(&left.to_le_bytes());
            }
            assert_eq!(
                custom_data_value(&inside, VSCODE_EDITOR_DATA),
                None,
                "inside cut={cut}"
            );
        }
    }

    #[test]
    fn a_lying_size_or_pair_count_gives_nothing() {
        let mut lying = pickle(&[(VSCODE_EDITOR_DATA, "x")]);
        lying[0] = 0xFF;
        assert_eq!(custom_data_value(&lying, VSCODE_EDITOR_DATA), None);
        // A pair count far beyond the data ends at the data's end.
        let mut many = pickle(&[("text/x-page", "a")]);
        many[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(custom_data_value(&many, VSCODE_EDITOR_DATA), None);
        let mut huge = 8u32.to_le_bytes().to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(custom_data_value(&huge, VSCODE_EDITOR_DATA), None);
    }
}
