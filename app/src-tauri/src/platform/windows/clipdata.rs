//! Writing the clipboard: the transient text and the restore of a
//! snapshot (`clipsnap`). Every function takes an [`Open`] clipboard, so it
//! runs while this thread holds it.
//!
//! Whatever nogoji writes carries the opt-out formats: its own text, and
//! the user's restored content too (the restore adds the ones the snapshot
//! lacked), so neither lands in the clipboard history or cloud sync.

use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

use super::clipboard::{os_error, sequence_number, Open};
use super::clipformat::{
    is_opt_out, register, utf16_with_nul, CF_UNICODETEXT, OPT_OUT_FORMATS, OPT_OUT_VALUE,
};
use super::clipsnap::{ClipboardSnapshot, Content, Entry};
use crate::log;
use crate::platform::Restored;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardWriteError {
    /// An opt-out format could not be registered; nothing was written.
    Register {
        format: String,
        os_error: i32,
    },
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
            Self::Register { format, os_error } => write!(
                f,
                "RegisterClipboardFormat {format} failed (os error {os_error})"
            ),
            Self::Empty { os_error } => write!(f, "EmptyClipboard failed (os error {os_error})"),
            Self::SetData { format, os_error } => {
                write!(f, "SetClipboardData {format} failed (os error {os_error})")
            }
        }
    }
}

/// Replaces the clipboard with the opt-out formats and then `text`. The
/// formats are registered before anything is emptied; if any write fails,
/// the clipboard is emptied again, so unmarked text never stays on it.
pub(super) fn write_transient_text(_open: &Open, text: &str) -> Result<(), ClipboardWriteError> {
    let mut formats: Vec<(u32, String, Vec<u8>)> = registered_marks()?
        .into_iter()
        .map(|(format, label)| (format, label, OPT_OUT_VALUE.to_vec()))
        .collect();
    // The text last, after its marks.
    formats.push((
        CF_UNICODETEXT,
        "CF_UNICODETEXT".to_owned(),
        utf16_with_nul(text),
    ));
    empty()?;
    for (format, label, bytes) in &formats {
        if let Err(os_error) = set_format(*format, bytes) {
            if let Err(error) = empty() {
                log::line(&format!(
                    "clipboard: emptying after a failed write: {error}"
                ));
            }
            return Err(ClipboardWriteError::SetData {
                format: label.clone(),
                os_error,
            });
        }
    }
    Ok(())
}

/// Replaces the clipboard with the opt-out formats and then the snapshot's
/// other formats, so the restored content does not come back into the
/// clipboard history (the snapshot's own opt-out formats, always "no", are
/// not written twice). The opt-out formats are registered before anything
/// is emptied, and if one cannot be written the clipboard is emptied: the
/// user's content never goes back unmarked. Any other format that will not
/// go back (or was not kept) is listed; the rest still do.
pub(super) fn restore(
    _open: &Open,
    snapshot: &ClipboardSnapshot,
) -> Result<Restored, ClipboardWriteError> {
    let marks = registered_marks()?;
    empty()?;
    for (format, label) in &marks {
        if let Err(os_error) = set_format(*format, &OPT_OUT_VALUE) {
            if let Err(error) = empty() {
                log::line(&format!(
                    "clipboard: emptying after a failed restore: {error}"
                ));
            }
            return Err(ClipboardWriteError::SetData {
                format: label.clone(),
                os_error,
            });
        }
    }
    let plan = restore_plan(&snapshot.entries);
    let mut failed_types = plan.unread;
    for (entry, bytes) in plan.writes {
        if set_format(entry.format, bytes).is_err() {
            failed_types.push(entry.label.clone());
        }
    }
    let types_without_data = plan.types_without_data;
    Ok(Restored {
        // Read again by the caller once the clipboard is closed.
        change_count: sequence_number(),
        attempts: 1,
        types_without_data,
        failed_types,
    })
}

/// The opt-out formats, registered, with their names for the log.
fn registered_marks() -> Result<Vec<(u32, String)>, ClipboardWriteError> {
    OPT_OUT_FORMATS
        .into_iter()
        .map(|name| {
            let label = format!("{name:?}");
            match register(name) {
                Ok(format) => Ok((format, label)),
                Err(os_error) => Err(ClipboardWriteError::Register {
                    format: label,
                    os_error,
                }),
            }
        })
        .collect()
}

/// What [`restore`] does with each format of a snapshot (other than the
/// opt-out ones it writes itself).
struct RestorePlan<'a> {
    /// Formats whose bytes are written back, in the snapshot's order.
    writes: Vec<(&'a Entry, &'a [u8])>,
    /// Formats nobody could read (OLE, handle formats such as CF_BITMAP or
    /// CF_ENHMETAFILE), and a format the snapshot dropped on purpose: left
    /// out, counted, not a failure.
    types_without_data: usize,
    /// Formats whose data the snapshot lost: reported as failed.
    unread: Vec<String>,
}

fn restore_plan(entries: &[Entry]) -> RestorePlan<'_> {
    let mut plan = RestorePlan {
        writes: Vec::new(),
        types_without_data: 0,
        unread: Vec::new(),
    };
    for entry in unmarked(entries) {
        match &entry.content {
            Content::Bytes(bytes) => plan.writes.push((entry, bytes)),
            Content::NoData | Content::Dropped => plan.types_without_data += 1,
            Content::ReadFailed | Content::TooBig | Content::OutOfTime => {
                plan.unread.push(entry.label.clone());
            }
        }
    }
    plan
}

/// The snapshot's formats other than the opt-out ones (written first, as
/// "no", by the restore itself).
fn unmarked(entries: &[Entry]) -> impl Iterator<Item = &Entry> {
    entries
        .iter()
        .filter(|entry| !is_opt_out(&entry.registered))
}

fn empty() -> Result<(), ClipboardWriteError> {
    // SAFETY: the clipboard is open by this thread with an owner window.
    unsafe { EmptyClipboard() }.map_err(|error| ClipboardWriteError::Empty {
        os_error: os_error(&error),
    })
}

/// Copies `bytes` into a new memory block and hands it to the clipboard.
/// The error is the failing call's OS error, read before anything else
/// can change it.
fn set_format(format: u32, bytes: &[u8]) -> Result<(), i32> {
    // SAFETY: the block is at least `bytes.len()` long and only written
    // between lock and unlock; the system owns it once SetClipboardData
    // succeeds, so it is freed here only on failure.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(|e| os_error(&e))?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            let _freed = GlobalFree(Some(memory));
            return Err(code);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _unlocked = GlobalUnlock(memory);
        if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let code = os_error(&error);
            let _freed = GlobalFree(Some(memory));
            return Err(code);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::clipsnap::entry_for_test;
    use super::*;

    #[test]
    fn the_restore_writes_the_marks_itself_and_skips_the_snapshot_copies() {
        let entries = [
            entry_for_test(0xC100, "CanIncludeInClipboardHistory", Content::OutOfTime),
            entry_for_test(13, "", Content::Bytes(vec![0, 0])),
            entry_for_test(
                0xC101,
                "ExcludeClipboardContentFromMonitorProcessing",
                Content::Bytes(OPT_OUT_VALUE.to_vec()),
            ),
            entry_for_test(0xC102, "HTML Format", Content::Bytes(vec![1])),
        ];
        let kept: Vec<u32> = unmarked(&entries).map(|entry| entry.format).collect();
        assert_eq!(kept, [13, 0xC102]);
    }

    /// A Calc copy: OLE and handle formats nobody can read beside the
    /// readable ones. They are counted, not failed, and the snapshot is
    /// complete, so the flow neither stops nor reports a lost format.
    #[test]
    fn a_format_without_data_is_counted_and_the_others_restored() {
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry_for_test(0xC200, "DataObject", Content::NoData),
                entry_for_test(
                    0xC201,
                    "Star Embed Source (XML)",
                    Content::Bytes(vec![1, 2]),
                ),
                entry_for_test(14, "", Content::NoData),
                entry_for_test(13, "", Content::Bytes(vec![0, 0])),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert!(snapshot.lost_formats().is_empty());
        let plan = restore_plan(&snapshot.entries);
        let written: Vec<u32> = plan.writes.iter().map(|(entry, _)| entry.format).collect();
        assert_eq!(written, [0xC201, 13]);
        assert_eq!(plan.types_without_data, 2);
        assert!(plan.unread.is_empty());
        let lost = [entry_for_test(8, "", Content::TooBig)];
        assert_eq!(restore_plan(&lost).unread, ["CF_DIB"]);
    }

    /// A Notepad copy as logged on Windows 11 (2026-12): its
    /// `EnterpriseDataProtectionId` cannot be read and is dropped; the
    /// snapshot is complete and everything else goes back.
    #[test]
    fn notepads_unreadable_protection_id_is_dropped_and_the_rest_restored() {
        let snapshot = ClipboardSnapshot {
            entries: vec![
                entry_for_test(0xC200, "DataObject", Content::NoData),
                entry_for_test(1, "", Content::Bytes(vec![0x61, 0])),
                entry_for_test(13, "", Content::Bytes(vec![0x61, 0, 0, 0])),
                entry_for_test(0xC201, "EnterpriseDataProtectionId", Content::Dropped),
                entry_for_test(0xC202, "Ole Private Data", Content::NoData),
                entry_for_test(16, "", Content::Bytes(vec![0x11, 0x04, 0, 0])),
                entry_for_test(7, "", Content::Bytes(vec![0x61, 0])),
            ],
            change_count: 7,
            ended_early: false,
        };
        assert!(snapshot.lost_formats().is_empty());
        let plan = restore_plan(&snapshot.entries);
        let written: Vec<u32> = plan.writes.iter().map(|(entry, _)| entry.format).collect();
        assert_eq!(written, [1, 13, 16, 7]);
        assert_eq!(plan.types_without_data, 3);
        assert!(plan.unread.is_empty());
    }

    #[test]
    fn all_three_marks_register() {
        let marks = registered_marks().expect("register");
        let labels: Vec<&str> = marks.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(
            labels,
            OPT_OUT_FORMATS
                .map(|name| format!("{name:?}"))
                .each_ref()
                .map(String::as_str)
        );
        assert!(marks.iter().all(|(format, _)| *format >= 0xC000));
    }
}
