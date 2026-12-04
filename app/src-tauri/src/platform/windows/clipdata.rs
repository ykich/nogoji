//! The clipboard's formats: the snapshot, the restore and the transient
//! text. Every function takes an [`Open`] clipboard, so it runs while this
//! thread holds it. The snapshot itself is plain Rust data and may be held
//! on any thread.

use windows::core::HSTRING;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use super::clipboard::{sequence_number, Open};
use crate::platform::{ChangeCount, Restored};

const CF_UNICODETEXT: u32 = 13;
/// Standard formats by number, for the log.
const STANDARD_FORMATS: [(u32, &str); 22] = [
    (1, "CF_TEXT"),
    (2, "CF_BITMAP"),
    (3, "CF_METAFILEPICT"),
    (4, "CF_SYLK"),
    (5, "CF_DIF"),
    (6, "CF_TIFF"),
    (7, "CF_OEMTEXT"),
    (8, "CF_DIB"),
    (9, "CF_PALETTE"),
    (10, "CF_PENDATA"),
    (11, "CF_RIFF"),
    (12, "CF_WAVE"),
    (13, "CF_UNICODETEXT"),
    (14, "CF_ENHMETAFILE"),
    (15, "CF_HDROP"),
    (16, "CF_LOCALE"),
    (17, "CF_DIBV5"),
    (0x80, "CF_OWNERDISPLAY"),
    (0x81, "CF_DSPTEXT"),
    (0x82, "CF_DSPBITMAP"),
    (0x83, "CF_DSPMETAFILEPICT"),
    (0x8E, "CF_DSPENHMETAFILE"),
];
/// Formats whose data is a GDI or other handle, not a block of memory, so
/// it cannot be copied as bytes: bitmaps, palettes, metafiles, owner
/// display, and the private and GDI-object ranges.
const HANDLE_FORMATS: [u32; 8] = [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
const PRIVATE_FORMATS: std::ops::RangeInclusive<u32> = 0x200..=0x3FF;
/// OLE's bookkeeping formats: they hold pointers into the program that
/// copied, which mean nothing once written back as bytes.
const OLE_FORMATS: [&str; 2] = ["DataObject", "Ole Private Data"];
/// Longest registered format name (`GetClipboardFormatNameW`).
const FORMAT_NAME_LEN: usize = 256;

/// Registered formats that keep text out of Windows' clipboard history,
/// its cloud sync, and clipboard managers that honour the first one. The
/// value is a DWORD 0 ("no"); for the first, only its presence counts.
const OPT_OUT_FORMATS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];
/// The value written for an opt-out format: DWORD 0.
const OPT_OUT_VALUE: [u8; 4] = 0u32.to_le_bytes();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardWriteError {
    Empty {
        os_error: i32,
    },
    /// Allocating, filling or handing over the format's memory failed.
    SetData {
        format: String,
        os_error: i32,
    },
}

impl std::fmt::Display for ClipboardWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty { os_error } => write!(f, "EmptyClipboard failed (HRESULT {os_error:#x})"),
            Self::SetData { format, os_error } => {
                write!(
                    f,
                    "SetClipboardData {format} failed (HRESULT {os_error:#x})"
                )
            }
        }
    }
}

/// One format. `data` is `None` when it could not be copied (a handle
/// format, OLE bookkeeping, or a read that failed).
struct Entry {
    format: u32,
    /// The name for the log (see [`format_label`]).
    label: String,
    data: Option<Vec<u8>>,
}

/// Every format of the clipboard, raw bytes, owned (so it can cross
/// threads). Deliberately not `Debug`: it may hold the user's text.
pub struct ClipboardSnapshot {
    entries: Vec<Entry>,
    change_count: ChangeCount,
}

impl ClipboardSnapshot {
    /// The sequence number the snapshot was taken at.
    pub fn change_count(&self) -> ChangeCount {
        self.change_count
    }

    /// Format names and byte sizes only, never content. Windows has one
    /// item with many formats (none when the clipboard is empty).
    pub fn describe(&self) -> String {
        let formats: Vec<String> = self.entries.iter().map(describe_entry).collect();
        let items = usize::from(!self.entries.is_empty());
        format!("items={items} [{}]", formats.join(", "))
    }
}

fn describe_entry(entry: &Entry) -> String {
    match &entry.data {
        Some(data) => format!("{}:{}B", entry.label, data.len()),
        None => format!("{}:<no data>", entry.label),
    }
}

/// The registered name of `format` (empty for a standard one).
fn registered_name(format: u32) -> String {
    let mut buffer = [0u16; FORMAT_NAME_LEN];
    // SAFETY: the buffer is writable for its length.
    let len = unsafe { GetClipboardFormatNameW(format, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0)])
}

/// A standard format by its constant's name; a registered one by its name,
/// quoted (a program chooses it); anything else by number.
fn format_label(format: u32, registered: &str) -> String {
    if let Some((_, name)) = STANDARD_FORMATS.iter().find(|(id, _)| *id == format) {
        return (*name).to_owned();
    }
    if registered.is_empty() {
        format!("{format:#x}")
    } else {
        format!("{registered:?}")
    }
}

fn is_opt_out(registered: &str) -> bool {
    OPT_OUT_FORMATS.contains(&registered)
}

fn is_copyable(format: u32, registered: &str) -> bool {
    !HANDLE_FORMATS.contains(&format)
        && !PRIVATE_FORMATS.contains(&format)
        && !OLE_FORMATS.contains(&registered)
}

/// Copies every format whose data is a block of memory.
pub(super) fn take_snapshot(_open: &Open) -> ClipboardSnapshot {
    let mut entries = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open (`_open`); 0 ends the list.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        let registered = registered_name(format);
        let data = if is_copyable(format, &registered) {
            read_format(format)
        } else {
            None
        };
        // An opt-out format whose data cannot be read (a password manager
        // may set it empty) still goes back, so the restored content stays
        // out of the clipboard history.
        let data = data.or_else(|| is_opt_out(&registered).then(|| OPT_OUT_VALUE.to_vec()));
        entries.push(Entry {
            format,
            label: format_label(format, &registered),
            data,
        });
    }
    ClipboardSnapshot {
        entries,
        change_count: sequence_number(),
    }
}

/// The bytes of `format`, or `None` when it is absent or not a block of
/// memory.
fn read_format(format: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open (callers hold `Open`); the handle stays
    // valid until it closes, and is only read between lock and unlock.
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(memory);
        if size == 0 {
            return None;
        }
        let bytes = GlobalLock(memory).cast::<u8>();
        if bytes.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(bytes, size).to_vec();
        // A failure only means the block was not locked twice.
        let _unlocked = GlobalUnlock(memory);
        Some(copy)
    }
}

/// The plain text, if any (`CF_UNICODETEXT`, up to its NUL).
pub(super) fn read_text(_open: &Open) -> Option<String> {
    read_format(CF_UNICODETEXT).map(|bytes| text_from_utf16(&bytes))
}

fn text_from_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn utf16_with_nul(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Replaces the clipboard with `text` and the opt-out formats.
pub(super) fn write_transient_text(_open: &Open, text: &str) -> Result<(), ClipboardWriteError> {
    let mut formats = vec![(
        CF_UNICODETEXT,
        "CF_UNICODETEXT".to_owned(),
        utf16_with_nul(text),
    )];
    for name in OPT_OUT_FORMATS {
        // SAFETY: the name is a NUL-terminated string alive for the call.
        let format = unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) };
        formats.push((format, format!("{name:?}"), OPT_OUT_VALUE.to_vec()));
    }
    empty()?;
    for (format, label, bytes) in &formats {
        set_format(*format, bytes).map_err(|os_error| ClipboardWriteError::SetData {
            format: label.clone(),
            os_error,
        })?;
    }
    Ok(())
}

/// Replaces the clipboard with the snapshot's formats. A format that will
/// not go back is listed; the rest still do.
pub(super) fn restore(
    _open: &Open,
    snapshot: &ClipboardSnapshot,
) -> Result<Restored, ClipboardWriteError> {
    empty()?;
    let mut failed_types = Vec::new();
    let mut types_without_data = 0;
    for entry in &snapshot.entries {
        match &entry.data {
            Some(bytes) => {
                if set_format(entry.format, bytes).is_err() {
                    failed_types.push(entry.label.clone());
                }
            }
            None => types_without_data += 1,
        }
    }
    Ok(Restored {
        // Read again by the caller once the clipboard is closed.
        change_count: sequence_number(),
        attempts: 1,
        types_without_data,
        failed_types,
    })
}

fn empty() -> Result<(), ClipboardWriteError> {
    // SAFETY: the clipboard is open by this thread with an owner window.
    unsafe { EmptyClipboard() }.map_err(|error| ClipboardWriteError::Empty {
        os_error: error.code().0,
    })
}

/// Copies `bytes` into a new memory block and hands it to the clipboard.
/// The error is the failing call's HRESULT.
fn set_format(format: u32, bytes: &[u8]) -> Result<(), i32> {
    // SAFETY: the block is at least `bytes.len()` long and only written
    // between lock and unlock; the system owns it once SetClipboardData
    // succeeds, so it is freed here only on failure.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(|e| e.code().0)?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _freed = GlobalFree(Some(memory));
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _unlocked = GlobalUnlock(memory);
        SetClipboardData(format, Some(HANDLE(memory.0))).map_err(|error| {
            let _freed = GlobalFree(Some(memory));
            error.code().0
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(format: u32, label: &str, data: Option<&[u8]>) -> Entry {
        Entry {
            format,
            label: label.to_owned(),
            data: data.map(<[u8]>::to_vec),
        }
    }

    #[test]
    fn describe_lists_format_names_and_sizes_but_not_content() {
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry(13, "CF_UNICODETEXT", Some(b"m\0a\0d\0e\0\0\0")),
                entry(0xC0FF, "\"HTML Format\"", Some(&[0; 40])),
                entry(2, "CF_BITMAP", None),
            ],
            change_count: 7,
        };
        let text = snapshot.describe();
        assert_eq!(
            text,
            "items=1 [CF_UNICODETEXT:10B, \"HTML Format\":40B, CF_BITMAP:<no data>]"
        );
        let empty = ClipboardSnapshot {
            entries: Vec::new(),
            change_count: 0,
        };
        assert_eq!(empty.describe(), "items=0 []");
    }

    #[test]
    fn formats_are_named_without_letting_a_program_forge_a_log_field() {
        assert_eq!(format_label(13, ""), "CF_UNICODETEXT");
        assert_eq!(format_label(0xC123, "HTML Format"), "\"HTML Format\"");
        assert_eq!(format_label(0xC124, "x\nkind=y"), "\"x\\nkind=y\"");
        assert_eq!(format_label(0x250, ""), "0x250");
    }

    #[test]
    fn only_memory_formats_are_copied() {
        assert!(is_copyable(13, ""));
        assert!(is_copyable(8, ""));
        assert!(is_copyable(0xC123, "HTML Format"));
        for handle in [2, 3, 9, 14, 0x80, 0x200, 0x3FF] {
            assert!(!is_copyable(handle, ""), "{handle:#x}");
        }
        assert!(!is_copyable(0xC010, "Ole Private Data"));
        assert!(!is_copyable(0xC011, "DataObject"));
    }

    #[test]
    fn the_three_opt_out_formats_are_known_by_name() {
        assert!(is_opt_out("ExcludeClipboardContentFromMonitorProcessing"));
        assert!(is_opt_out("CanIncludeInClipboardHistory"));
        assert!(is_opt_out("CanUploadToCloudClipboard"));
        assert!(!is_opt_out("HTML Format"));
        assert_eq!(OPT_OUT_VALUE, [0, 0, 0, 0]);
    }

    #[test]
    fn text_round_trips_through_utf16_and_stops_at_the_nul() {
        let made_up = "テスト用の文 x";
        let bytes = utf16_with_nul(made_up);
        assert_eq!(bytes.len(), (made_up.encode_utf16().count() + 1) * 2);
        assert_eq!(text_from_utf16(&bytes), made_up);
        let mut padded = bytes.clone();
        padded.extend([0x41, 0, 0x42, 0]);
        assert_eq!(text_from_utf16(&padded), made_up);
    }
}
