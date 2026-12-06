//! The clipboard, reached from the flow's thread. Each function opens the
//! clipboard once, so what must be read or decided together (text and
//! sequence number, the check and the restore) happens while nobody else
//! can write.
//!
//! The change count is `GetClipboardSequenceNumber`, which moves on every
//! change by anyone. Nothing is ever logged but format names and sizes,
//! and, after nogoji's copy, which program wrote the clipboard.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::thread::sleep;
use std::time::Duration;

use tauri::AppHandle;
use windows::core::w;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

use super::apps;
use super::clipdata;
use super::clipsnap::{self, ClipboardSnapshot};
use super::drive::TargetRefusal;
use super::linecopy;
use crate::log;
use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

/// How often, and how far apart, opening the clipboard is tried while
/// another program holds it.
const OPEN_ATTEMPTS: u32 = 20;
const OPEN_RETRY: Duration = Duration::from_millis(25);

/// A clipboard call that did not complete.
#[derive(Debug)]
pub enum ClipboardCallError {
    /// Another program kept the clipboard open.
    Busy { attempts: u32 },
    /// A Win32 call failed.
    Call { what: &'static str, os_error: i32 },
}

impl ClipboardCallError {
    /// True when another app holds the clipboard, so a later try may work.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Busy { .. })
    }

    pub(super) fn call(what: &'static str, error: &windows::core::Error) -> Self {
        Self::Call {
            what,
            os_error: os_error(error),
        }
    }
}

/// The Win32 error code inside `error` (its HRESULT when it holds none).
pub(super) fn os_error(error: &windows::core::Error) -> i32 {
    const WIN32_FACILITY: u32 = 0x8007_0000;
    let code = error.code().0 as u32;
    if code & 0xFFFF_0000 == WIN32_FACILITY {
        (code & 0xFFFF) as i32
    } else {
        code as i32
    }
}

/// True when OpenClipboard failed because another program holds the
/// clipboard: access denied, or no error code at all (which OpenClipboard
/// can also report while another program has it open).
fn held_by_another(error: &windows::core::Error) -> bool {
    let code = os_error(error);
    code == 0 || code == ERROR_ACCESS_DENIED.0 as i32
}

impl std::fmt::Display for ClipboardCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy { attempts } => write!(
                f,
                "clipboard busy: another program held it for {attempts} tries"
            ),
            Self::Call { what, os_error } => write!(f, "{what} failed (os error {os_error})"),
        }
    }
}

/// The sequence number now. Needs no open clipboard.
pub(super) fn sequence_number() -> ChangeCount {
    // SAFETY: a plain query (0 when this process may not use the clipboard).
    let number = unsafe { GetClipboardSequenceNumber() };
    // Lossless on 64-bit Windows, the only target built; on 32-bit it would
    // wrap the same way every time, which keeps comparisons right.
    number as ChangeCount
}

/// A hidden message-only window that owns the clipboard while it is open
/// (`EmptyClipboard` needs an owner for `SetClipboardData` to work). It
/// belongs to this thread and is destroyed when the clipboard is closed.
struct OwnerWindow(HWND);

impl OwnerWindow {
    fn new() -> Result<Self, ClipboardCallError> {
        // SAFETY: the system "STATIC" class; no menu, instance or data.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map(Self)
        .map_err(|error| ClipboardCallError::call("CreateWindowExW", &error))
    }
}

impl Drop for OwnerWindow {
    fn drop(&mut self) {
        // SAFETY: the window was created on this thread and is not used
        // after this. A failure leaves only a hidden window behind.
        let _destroyed = unsafe { DestroyWindow(self.0) };
    }
}

/// The clipboard, open for this thread until dropped. The clipboard is
/// closed before the owner window goes (fields drop after `drop`).
pub(super) struct Open {
    _owner: OwnerWindow,
}

impl Open {
    /// Opens the clipboard, retrying while another program holds it.
    pub(super) fn new() -> Result<Self, ClipboardCallError> {
        let owner = OwnerWindow::new()?;
        for attempt in 1..=OPEN_ATTEMPTS {
            // SAFETY: the owner is a live window of this thread.
            match unsafe { OpenClipboard(Some(owner.0)) } {
                Ok(()) => return Ok(Self { _owner: owner }),
                Err(error) if !held_by_another(&error) => {
                    return Err(ClipboardCallError::call("OpenClipboard", &error));
                }
                Err(_) if attempt < OPEN_ATTEMPTS => sleep(OPEN_RETRY),
                Err(_) => {}
            }
        }
        Err(ClipboardCallError::Busy {
            attempts: OPEN_ATTEMPTS,
        })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard in `new`. A failure
        // means it is already closed.
        let _closed = unsafe { CloseClipboard() };
    }
}

pub fn change_count(_app: &AppHandle) -> Result<ChangeCount, ClipboardCallError> {
    Ok(sequence_number())
}

/// Every format whose data is a block of memory, copied.
pub fn snapshot(_app: &AppHandle) -> Result<ClipboardSnapshot, ClipboardCallError> {
    let open = Open::new()?;
    Ok(clipsnap::take_snapshot(&open))
}

/// The text, the sequence number and the line-copy mark, all read while
/// the clipboard is open, so they belong to the same copy. The mark is
/// set even without text; the caller lets it win.
///
/// It is called only after nogoji's own Ctrl+C, once the sequence number
/// has moved, so it also tells which program wrote the clipboard: the
/// owner is taken before the text is read, and named and logged once the
/// clipboard is closed again (see [`log_writer_once`]). Another process
/// than the target's refuses the copy ([`writer_refusal`]).
pub fn read_text(_app: &AppHandle) -> Result<TextRead, ClipboardCallError> {
    let (text, change_count, from_empty_selection, owner) = {
        let open = Open::new()?;
        let owner = owner_now(&open);
        (
            clipsnap::read_text(&open),
            sequence_number(),
            linecopy::from_empty_selection(&open),
            owner,
        )
    };
    let named = match owner {
        Owner::Process(pid) if pid != 0 => Some(apps::clipboard_writer(pid)),
        Owner::Null | Owner::Error(_) | Owner::Process(_) => None,
    };
    log_writer_once(
        owner,
        named.as_ref().map(|(_, line)| line.as_str()),
        change_count,
    );
    Ok(TextRead {
        text,
        change_count,
        from_empty_selection,
        refused: writer_refusal(named.and_then(|(writer, _)| writer)),
    })
}

/// Only a write by another process than the target's (a helper, a
/// clipboard tool, another program) refuses the copy: what it wrote may
/// not be the selection. No owner, a failed query, a gone owner window,
/// an unknown target (`None`), nogoji and the target's own process go
/// ahead.
fn writer_refusal(writer: Option<apps::Writer>) -> Option<TargetRefusal> {
    (writer == Some(apps::Writer::OtherProcess)).then_some(TargetRefusal::OtherWriter)
}

/// Who owned the clipboard when it was read.
#[derive(Debug, Clone, Copy)]
enum Owner {
    /// No owner window: written with `OpenClipboard(NULL)`, or its owner
    /// window is gone. nogoji's own writes read so too (its owner window
    /// is destroyed when the clipboard is closed).
    Null,
    /// The query failed, with Windows' error number.
    Error(i32),
    /// The owner window's process (0: the window went away in between).
    Process(u32),
}

/// Only the two quick queries, while the clipboard is open (`_open`
/// proves it), so nobody else is kept waiting.
fn owner_now(_open: &Open) -> Owner {
    // SAFETY: a plain query; the clipboard is open, so the owner cannot
    // change while it is read.
    match unsafe { GetClipboardOwner() } {
        Ok(owner) if !owner.is_invalid() => Owner::Process(apps::window_pid(owner)),
        Ok(_) => Owner::Null,
        Err(error) if error.code().is_ok() => Owner::Null,
        Err(error) => Owner::Error(os_error(&error)),
    }
}

/// The sequence number whose writer was last logged, so reading the same
/// state twice gives one line. A count that moved in between (a clipboard
/// tool writing after the target, say) is a new state and gets its own
/// line, not tied to the same Ctrl+C.
static WRITER_LOGGED_FOR: AtomicIsize = AtomicIsize::new(0);

/// Logs who wrote the clipboard: `owner=null`, `owner=error code=N`,
/// `owner=gone`, or nogoji, the target's process or another process with
/// the program's and the target's file names (`named`, the owner process
/// as [`apps::clipboard_writer`] put it). A copy seen only after the wait
/// timed out (`copy: LATE`) is not read here and gets no line.
fn log_writer_once(owner: Owner, named: Option<&str>, change_count: ChangeCount) {
    if WRITER_LOGGED_FOR.swap(change_count, Ordering::Relaxed) == change_count {
        return;
    }
    let writer = match (owner, named) {
        (Owner::Null, _) => "owner=null".to_owned(),
        (Owner::Error(code), _) => format!("owner=error code={code}"),
        (Owner::Process(_), Some(named)) => named.to_owned(),
        (Owner::Process(_), None) => "owner=gone".to_owned(),
    };
    log::line(&format!("copy writer {writer} change_count={change_count}"));
}

/// Writes `text` with the formats that keep it out of the clipboard
/// history, cloud sync and clipboard managers. Returns the sequence number
/// after the clipboard is closed.
pub fn write_transient(
    _app: &AppHandle,
    text: String,
) -> Result<Result<ChangeCount, WriteFailed>, ClipboardCallError> {
    let open = Open::new()?;
    let written = clipdata::write_transient_text(&open, &text);
    drop(open);
    Ok(written
        .map(|()| sequence_number())
        .map_err(|error| WriteFailed {
            error,
            change_count: sequence_number(),
        }))
}

/// Puts the snapshot back, unless something else wrote to the clipboard
/// since `expected` (then the newer content wins). The check and the write
/// happen while the clipboard is open.
pub fn restore_if_unchanged(
    _app: &AppHandle,
    snapshot: ClipboardSnapshot,
    expected: ChangeCount,
) -> Result<RestoreReport, ClipboardCallError> {
    let open = Open::new()?;
    let current = sequence_number();
    if current != expected {
        return Ok(RestoreReport::Skipped { current, expected });
    }
    let restored = clipdata::restore(&open, &snapshot);
    drop(open);
    Ok(match restored {
        Ok(mut restored) => {
            restored.change_count = sequence_number();
            RestoreReport::Restored(restored)
        }
        Err(error) => RestoreReport::Failed(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{Error, HRESULT};
    use windows::Win32::Foundation::ERROR_INVALID_PARAMETER;

    #[test]
    fn win32_errors_are_reported_as_their_os_error_number() {
        let denied = Error::from_hresult(ERROR_ACCESS_DENIED.to_hresult());
        assert_eq!(os_error(&denied), 5);
        assert!(held_by_another(&denied));
        let invalid = Error::from_hresult(ERROR_INVALID_PARAMETER.to_hresult());
        assert_eq!(os_error(&invalid), 87);
        assert!(!held_by_another(&invalid));
        // E_FAIL holds no Win32 code: kept whole.
        let e_fail = Error::from_hresult(HRESULT(0x8000_4005_u32 as i32));
        assert_eq!(os_error(&e_fail), 0x8000_4005_u32 as i32);
    }

    #[test]
    fn no_error_code_counts_as_held() {
        assert!(held_by_another(&Error::from_hresult(HRESULT(0))));
    }

    #[test]
    fn only_another_process_writing_the_clipboard_refuses_the_copy() {
        assert_eq!(
            writer_refusal(Some(apps::Writer::OtherProcess)),
            Some(TargetRefusal::OtherWriter)
        );
        assert_eq!(writer_refusal(Some(apps::Writer::SameProcess)), None);
        assert_eq!(writer_refusal(Some(apps::Writer::Nogoji)), None);
        // No owner, a failed query or a gone owner window: nobody named.
        assert_eq!(writer_refusal(None), None);
    }
}
