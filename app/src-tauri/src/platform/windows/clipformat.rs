//! Clipboard formats: their names for the log, which ones can be copied as
//! bytes, the opt-out formats, and the text encoding. No clipboard access
//! beyond asking a format's registered name.

use windows::core::HSTRING;
use windows::Win32::System::DataExchange::{GetClipboardFormatNameW, RegisterClipboardFormatW};

pub(super) const CF_UNICODETEXT: u32 = 13;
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

/// Registered formats that keep content out of Windows' clipboard history,
/// its cloud sync, and clipboard managers that honour the first one.
pub(super) const OPT_OUT_FORMATS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];
/// The value written for an opt-out format: DWORD 0 ("no"); for the first
/// only its presence counts.
pub(super) const OPT_OUT_VALUE: [u8; 4] = 0u32.to_le_bytes();

/// The registered name of `format` (empty for a standard one).
pub(super) fn registered_name(format: u32) -> String {
    let mut buffer = [0u16; FORMAT_NAME_LEN];
    // SAFETY: the buffer is writable for its length.
    let len = unsafe { GetClipboardFormatNameW(format, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0)])
}

/// The number of the registered format `name`, or the OS error when it
/// could not be registered.
pub(super) fn register(name: &str) -> Result<u32, i32> {
    // SAFETY: the name is a NUL-terminated string alive for the call.
    match unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) } {
        0 => Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)),
        format => Ok(format),
    }
}

/// A standard format by its constant's name; a registered one by its name,
/// quoted (a program chooses it); anything else by number.
pub(super) fn format_label(format: u32, registered: &str) -> String {
    if let Some((_, name)) = STANDARD_FORMATS.iter().find(|(id, _)| *id == format) {
        return (*name).to_owned();
    }
    if registered.is_empty() {
        format!("{format:#x}")
    } else {
        format!("{registered:?}")
    }
}

/// An older mark some programs (KeePass, older clipboard managers) put on
/// what they copy, for clipboard viewers to ignore; only its presence
/// counts.
const PRESENCE_MARKS: [&str; 1] = ["Clipboard Viewer Ignore"];

pub(super) fn is_opt_out(registered: &str) -> bool {
    OPT_OUT_FORMATS.contains(&registered)
}

pub(super) fn is_presence_mark(registered: &str) -> bool {
    PRESENCE_MARKS.contains(&registered)
}

pub(super) fn is_copyable(format: u32, registered: &str) -> bool {
    !HANDLE_FORMATS.contains(&format)
        && !PRIVATE_FORMATS.contains(&format)
        && !OLE_FORMATS.contains(&registered)
}

pub(super) fn text_from_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

pub(super) fn utf16_with_nul(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_three_opt_out_formats_are_known_by_name_and_register() {
        for name in OPT_OUT_FORMATS {
            assert!(is_opt_out(name));
            let format = register(name).expect("register");
            // Registered formats are numbered from 0xC000.
            assert!(format >= 0xC000, "{format:#x}");
            assert_eq!(registered_name(format), name);
        }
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
