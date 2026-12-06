//! The clipboard snapshot: every format, copied as bytes while the
//! clipboard is open, then plain Rust data that may be held on any thread.
//!
//! The snapshot has limits, because reading a format the copying program
//! renders only on request (delayed rendering) can be slow, and the
//! clipboard stays held meanwhile: a size limit per format and in all, and
//! a time budget. A format past a limit is not kept; `describe` says which,
//! and the restore lists it among the failed types. One slow format can
//! still take as long as Windows lets it; the budget stops the formats
//! after it, small ones too (their size is only known once they are
//! rendered, which is the slow part). The opt-out formats are never read:
//! they always go back as "no" (see [`snapshot_content`]).

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{SetLastError, HGLOBAL, WIN32_ERROR};
use windows::Win32::System::DataExchange::{EnumClipboardFormats, GetClipboardData};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

use super::clipboard::{sequence_number, Open};
use super::clipformat::{
    format_label, is_copyable, is_opt_out, is_presence_mark, registered_name, text_from_utf16,
    CF_UNICODETEXT, OPT_OUT_VALUE,
};
use crate::log;
use crate::platform::ChangeCount;

/// Largest format kept (a 4K screenshot as a DIB is about 32 MiB).
const MAX_FORMAT_BYTES: usize = 64 << 20;
/// Largest snapshot in all (bitmaps often come as both DIB and DIBV5).
const MAX_SNAPSHOT_BYTES: usize = 128 << 20;
/// How long reading the formats may take in all.
const SNAPSHOT_TIME_BUDGET: Duration = Duration::from_secs(2);

/// What the snapshot holds of one format.
pub(super) enum Content {
    Bytes(Vec<u8>),
    /// A handle format, OLE bookkeeping, or a format with no data.
    NoData,
    /// `GetClipboardData` or `GlobalLock` failed.
    ReadFailed,
    /// Past [`MAX_FORMAT_BYTES`] or [`MAX_SNAPSHOT_BYTES`].
    TooBig,
    /// Not read: [`SNAPSHOT_TIME_BUDGET`] was used up.
    OutOfTime,
    /// [`DROPPABLE_WHEN_UNREADABLE`] that could not be read: left out on
    /// purpose, not lost, and not restored.
    Dropped,
}

/// The one format whose failed read does not make the snapshot
/// incomplete. Notepad (Windows 11) adds it to ordinary copies, also on a
/// PC without a Windows Information Protection policy, and it cannot be
/// read back; without this, the hotkey would stop in Notepad after every
/// copy made there. Matched by its exact registered name.
const DROPPABLE_WHEN_UNREADABLE: &str = "EnterpriseDataProtectionId";

pub(super) struct Entry {
    pub(super) format: u32,
    /// The registered name (empty for a standard format).
    pub(super) registered: String,
    /// The name for the log (see [`format_label`]).
    pub(super) label: String,
    pub(super) content: Content,
}

/// Every format of the clipboard, raw bytes, owned (so it can cross
/// threads). Deliberately not `Debug`: it may hold the user's text.
pub struct ClipboardSnapshot {
    pub(super) entries: Vec<Entry>,
    pub(super) change_count: ChangeCount,
    /// The format list ended on an error: the formats after it have no
    /// entry at all.
    pub(super) ended_early: bool,
}

/// What [`ClipboardSnapshot::lost_formats`] names for formats that a cut
/// short format list never showed.
const CUT_SHORT_MARK: &str = "<format list cut short>";

impl ClipboardSnapshot {
    /// The sequence number the snapshot was taken at.
    pub fn change_count(&self) -> ChangeCount {
        self.change_count
    }

    /// Formats whose data the snapshot lost (`<too big>`, `<out of time>`,
    /// `<read failed>`), by their log names: a restore would not bring them
    /// back. Formats left out on purpose (handle formats, OLE bookkeeping,
    /// formats with no data: `<no data>`; [`DROPPABLE_WHEN_UNREADABLE`]
    /// when it cannot be read: `<dropped>`) are not lost; nor are the opt-out
    /// formats, which are always kept. A format list cut short by an error
    /// adds [`CUT_SHORT_MARK`]: the formats after it were never seen.
    pub fn lost_formats(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| is_lost(&entry.content))
            .map(|entry| entry.label.clone())
            .chain(self.ended_early.then(|| CUT_SHORT_MARK.to_owned()))
            .collect()
    }

    /// Format names and byte sizes only, never content. Windows has one
    /// item with many formats (none when the clipboard is empty).
    pub fn describe(&self) -> String {
        let formats: Vec<String> = self.entries.iter().map(describe_entry).collect();
        let items = usize::from(!self.entries.is_empty());
        format!("items={items} [{}]", formats.join(", "))
    }
}

/// True when the format had data the snapshot could not keep.
fn is_lost(content: &Content) -> bool {
    match content {
        Content::Bytes(_) | Content::NoData | Content::Dropped => false,
        Content::ReadFailed | Content::TooBig | Content::OutOfTime => true,
    }
}

/// `content` as kept: a failed read of [`DROPPABLE_WHEN_UNREADABLE`] is
/// dropped; anything else, that format too when it was read or was past a
/// limit, stays as it is.
fn kept_or_dropped(registered: &str, content: Content) -> Content {
    match content {
        Content::ReadFailed if registered == DROPPABLE_WHEN_UNREADABLE => Content::Dropped,
        other => other,
    }
}

fn describe_entry(entry: &Entry) -> String {
    let label = &entry.label;
    match &entry.content {
        Content::Bytes(data) => format!("{label}:{}B", data.len()),
        Content::NoData => format!("{label}:<no data>"),
        Content::ReadFailed => format!("{label}:<read failed>"),
        Content::TooBig => format!("{label}:<too big>"),
        Content::OutOfTime => format!("{label}:<out of time>"),
        Content::Dropped => format!("{label}:<dropped>"),
    }
}

/// Copies every format whose data is a block of memory, within the limits.
pub(super) fn take_snapshot(_open: &Open) -> ClipboardSnapshot {
    let started = Instant::now();
    let mut kept_bytes = 0usize;
    let mut entries = Vec::new();
    let mut format = 0;
    let ended_early = loop {
        // SAFETY: the clipboard is open (`_open`); 0 ends the list. The
        // last error is cleared first, so a code left by the calls for
        // the previous format (GetClipboardFormatNameW fails for every
        // standard format) is never read as the list's own.
        format = unsafe {
            SetLastError(WIN32_ERROR(0));
            EnumClipboardFormats(format)
        };
        if format == 0 {
            break list_ended_early();
        }
        let registered = registered_name(format);
        let out_of_time = started.elapsed() >= SNAPSHOT_TIME_BUDGET;
        let room = MAX_SNAPSHOT_BYTES.saturating_sub(kept_bytes);
        let content = snapshot_content(format, &registered, out_of_time, || {
            read_limited(format, room)
        });
        if matches!(content, Content::Dropped) {
            log::line(&format!(
                "clipboard: dropped unreadable format {DROPPABLE_WHEN_UNREADABLE}"
            ));
        }
        if let Content::Bytes(data) = &content {
            kept_bytes += data.len();
        }
        entries.push(Entry {
            format,
            label: format_label(format, &registered),
            registered,
            content,
        });
    };
    ClipboardSnapshot {
        entries,
        change_count: sequence_number(),
        ended_early,
    }
}

/// What to keep of one format. An opt-out format is not read and always
/// goes back as "no" (DWORD 0), so the restored content stays out of the
/// clipboard history and cloud sync whatever its data was, and the time
/// budget never drops it. A failed read of [`DROPPABLE_WHEN_UNREADABLE`]
/// is dropped ([`kept_or_dropped`]).
fn snapshot_content(
    format: u32,
    registered: &str,
    out_of_time: bool,
    read: impl FnOnce() -> Content,
) -> Content {
    if is_opt_out(registered) {
        Content::Bytes(OPT_OUT_VALUE.to_vec())
    } else if is_presence_mark(registered) {
        // Kept unread too, so the budget never drops it.
        Content::Bytes(Vec::new())
    } else if !is_copyable(format, registered) {
        Content::NoData
    } else if out_of_time {
        Content::OutOfTime
    } else {
        kept_or_dropped(registered, read())
    }
}

/// `EnumClipboardFormats` gave 0: the end of the list, or an error that
/// cut it short (logged and true; the snapshot then lacks the formats
/// after it).
fn list_ended_early() -> bool {
    let error = std::io::Error::last_os_error();
    let Some(code) = error.raw_os_error().filter(|code| *code != 0) else {
        return false;
    };
    log::line(&format!(
        "clipboard: format list ended early (os error {code})"
    ));
    true
}

/// The bytes of `format`, unless absent, not a block of memory, or larger
/// than [`MAX_FORMAT_BYTES`] or `room`.
fn read_limited(format: u32, room: usize) -> Content {
    // SAFETY: the clipboard is open (callers hold `Open`); the handle stays
    // valid until it closes, and is only read between lock and unlock.
    unsafe {
        let Ok(handle) = GetClipboardData(format) else {
            return Content::ReadFailed;
        };
        let memory = HGLOBAL(handle.0);
        let size = GlobalSize(memory);
        if size == 0 {
            return Content::NoData;
        }
        if size > MAX_FORMAT_BYTES || size > room {
            return Content::TooBig;
        }
        let bytes = GlobalLock(memory).cast::<u8>();
        if bytes.is_null() {
            return Content::ReadFailed;
        }
        let copy = std::slice::from_raw_parts(bytes, size).to_vec();
        // A failure only means the block was not locked twice.
        let _unlocked = GlobalUnlock(memory);
        Content::Bytes(copy)
    }
}

/// The plain text, if any (`CF_UNICODETEXT`, up to its NUL).
pub(super) fn read_text(_open: &Open) -> Option<String> {
    match read_limited(CF_UNICODETEXT, MAX_FORMAT_BYTES) {
        Content::Bytes(bytes) => Some(text_from_utf16(&bytes)),
        _ => None,
    }
}

/// The bytes of `format`, if it is there as a block of memory of at most
/// `max` bytes.
pub(super) fn read_bytes(_open: &Open, format: u32, max: usize) -> Option<Vec<u8>> {
    match read_limited(format, max) {
        Content::Bytes(bytes) => Some(bytes),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn entry_for_test(format: u32, registered: &str, content: Content) -> Entry {
    Entry {
        format,
        registered: registered.to_owned(),
        label: format_label(format, registered),
        content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unread() -> Content {
        panic!("must not be read")
    }

    #[test]
    fn describe_lists_format_names_and_sizes_but_not_content() {
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry_for_test(13, "", Content::Bytes(b"m\0a\0d\0e\0\0\0".to_vec())),
                entry_for_test(0xC0FF, "HTML Format", Content::Bytes(vec![0; 40])),
                entry_for_test(2, "", Content::NoData),
                entry_for_test(8, "", Content::TooBig),
                entry_for_test(17, "", Content::OutOfTime),
                entry_for_test(1, "", Content::ReadFailed),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert_eq!(
            snapshot.describe(),
            "items=1 [CF_UNICODETEXT:10B, \"HTML Format\":40B, CF_BITMAP:<no data>, \
             CF_DIB:<too big>, CF_DIBV5:<out of time>, CF_TEXT:<read failed>]"
        );
        let empty = ClipboardSnapshot {
            entries: Vec::new(),
            change_count: 0,
            ended_early: false,
        };
        assert_eq!(empty.describe(), "items=0 []");
    }

    #[test]
    fn only_formats_with_lost_data_make_the_snapshot_incomplete() {
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry_for_test(13, "", Content::Bytes(vec![0, 0])),
                entry_for_test(2, "", Content::NoData),
                entry_for_test(
                    0xC100,
                    "CanIncludeInClipboardHistory",
                    Content::Bytes(OPT_OUT_VALUE.to_vec()),
                ),
                entry_for_test(8, "", Content::TooBig),
                entry_for_test(17, "", Content::OutOfTime),
                entry_for_test(0xC0FF, "HTML Format", Content::ReadFailed),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert_eq!(
            snapshot.lost_formats(),
            ["CF_DIB", "CF_DIBV5", "\"HTML Format\""]
        );
        let complete = ClipboardSnapshot {
            entries: vec![
                entry_for_test(13, "", Content::Bytes(vec![0, 0])),
                entry_for_test(2, "", Content::NoData),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert!(complete.lost_formats().is_empty());
        // A list cut short by an error lost the formats after it, even
        // when every format it showed was kept.
        let cut_short = ClipboardSnapshot {
            entries: vec![entry_for_test(13, "", Content::Bytes(vec![0, 0]))],
            change_count: 7,
            ended_early: true,
        };
        assert_eq!(cut_short.lost_formats(), [CUT_SHORT_MARK]);
    }

    #[test]
    fn only_the_protection_id_is_dropped_and_only_when_unreadable() {
        let id = DROPPABLE_WHEN_UNREADABLE;
        assert!(matches!(
            kept_or_dropped(id, Content::ReadFailed),
            Content::Dropped
        ));
        // Read, or past a limit: kept as it is.
        assert!(matches!(
            kept_or_dropped(id, Content::Bytes(vec![1])),
            Content::Bytes(_)
        ));
        assert!(matches!(
            kept_or_dropped(id, Content::TooBig),
            Content::TooBig
        ));
        assert!(matches!(
            kept_or_dropped(id, Content::OutOfTime),
            Content::OutOfTime
        ));
        // Any other unreadable format is still lost, a near name too.
        for name in [
            "HTML Format",
            "enterprisedataprotectionid",
            "EnterpriseDataProtectionIdX",
            "",
        ] {
            assert!(
                matches!(
                    kept_or_dropped(name, Content::ReadFailed),
                    Content::ReadFailed
                ),
                "{name}"
            );
        }
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry_for_test(0xC201, id, Content::Dropped),
                entry_for_test(0xC0FF, "HTML Format", Content::ReadFailed),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert_eq!(snapshot.lost_formats(), ["\"HTML Format\""]);
        assert_eq!(
            snapshot.describe(),
            "items=1 [\"EnterpriseDataProtectionId\":<dropped>, \"HTML Format\":<read failed>]"
        );
    }

    #[test]
    fn an_opt_out_format_is_kept_as_no_even_out_of_time() {
        for out_of_time in [false, true] {
            let content =
                snapshot_content(0xC100, "CanIncludeInClipboardHistory", out_of_time, unread);
            assert!(
                matches!(content, Content::Bytes(ref data) if data == &OPT_OUT_VALUE),
                "out_of_time={out_of_time}"
            );
        }
    }

    #[test]
    fn the_clipboard_viewer_ignore_mark_is_kept_unread() {
        let content = snapshot_content(0xC200, "Clipboard Viewer Ignore", true, unread);
        assert!(matches!(content, Content::Bytes(ref data) if data.is_empty()));
    }

    #[test]
    fn other_formats_are_read_within_the_budget_only() {
        assert!(matches!(
            snapshot_content(13, "", true, unread),
            Content::OutOfTime
        ));
        assert!(matches!(
            snapshot_content(2, "", false, unread),
            Content::NoData
        ));
        assert!(matches!(
            snapshot_content(13, "", false, || Content::Bytes(vec![1])),
            Content::Bytes(_)
        ));
    }

    /// The snapshot's own path drops the protection id when its read
    /// fails, and only then.
    #[test]
    fn the_snapshot_drops_an_unreadable_protection_id() {
        let id = DROPPABLE_WHEN_UNREADABLE;
        assert!(matches!(
            snapshot_content(0xC201, id, false, || Content::ReadFailed),
            Content::Dropped
        ));
        assert!(matches!(
            snapshot_content(0xC201, id, true, unread),
            Content::OutOfTime
        ));
        assert!(matches!(
            snapshot_content(0xC0FF, "HTML Format", false, || Content::ReadFailed),
            Content::ReadFailed
        ));
    }

    #[test]
    fn the_limits_leave_room_for_a_4k_screenshot_twice() {
        let screenshot_4k = 3840 * 2160 * 4 + 124;
        assert!(screenshot_4k < MAX_FORMAT_BYTES);
        assert!(2 * screenshot_4k < MAX_SNAPSHOT_BYTES);
    }
}
