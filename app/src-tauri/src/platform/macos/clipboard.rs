//! The general pasteboard, reached from the flow's background thread.
//! Each function is exactly one short hop to the main thread: what must be
//! read or decided together (text and changeCount, the check and the
//! restore, a failed write and the changeCount after it) happens in that
//! one turn.

use tauri::AppHandle;

use super::linecopy;
use super::main_thread::{on_main, MainThreadError};
use super::pasteboard::{self, Snapshot};
use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

/// A clipboard call that did not complete. On macOS only the hop to the
/// main thread can fail; the pasteboard is never held by another app.
#[derive(Debug)]
pub struct ClipboardCallError(MainThreadError);

impl ClipboardCallError {
    /// True when another app holds the clipboard, so a later try may work.
    /// Never on macOS.
    pub fn is_busy(&self) -> bool {
        false
    }
}

impl std::fmt::Display for ClipboardCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The main-thread error's own text, unchanged.
        self.0.fmt(f)
    }
}

pub fn change_count(app: &AppHandle) -> Result<ChangeCount, ClipboardCallError> {
    on_main(app, |_| pasteboard::general().changeCount()).map_err(ClipboardCallError)
}

pub fn snapshot(app: &AppHandle) -> Result<Snapshot, ClipboardCallError> {
    on_main(app, |_| pasteboard::take_snapshot(&pasteboard::general())).map_err(ClipboardCallError)
}

/// Text, line-copy marker and changeCount are read in the same main-thread
/// turn, so all three belong to that changeCount.
pub fn read_text(app: &AppHandle) -> Result<TextRead, ClipboardCallError> {
    on_main(app, |_| {
        let general = pasteboard::general();
        TextRead {
            text: pasteboard::read_string(&general),
            from_empty_selection: linecopy::from_empty_selection(&general),
            change_count: general.changeCount(),
            refused: None,
        }
    })
    .map_err(ClipboardCallError)
}

/// Writes `text` with the clipboard-history opt-out markers.
/// Returns the new changeCount.
pub fn write_transient(
    app: &AppHandle,
    text: String,
) -> Result<Result<ChangeCount, WriteFailed>, ClipboardCallError> {
    on_main(app, move |_| {
        let general = pasteboard::general();
        pasteboard::write_transient_string(&general, &text).map_err(|error| WriteFailed {
            error,
            change_count: general.changeCount(),
        })
    })
    .map_err(ClipboardCallError)
}

/// Puts the snapshot back, unless something else wrote to the pasteboard
/// since `expected` (then the newer content wins). The check and the
/// write happen in one main-thread turn.
pub fn restore_if_unchanged(
    app: &AppHandle,
    snapshot: Snapshot,
    expected: ChangeCount,
) -> Result<RestoreReport, ClipboardCallError> {
    on_main(app, move |_| {
        let general = pasteboard::general();
        let current = general.changeCount();
        if current != expected {
            return RestoreReport::Skipped { current, expected };
        }
        match pasteboard::restore(&general, &snapshot) {
            Ok(restored) => RestoreReport::Restored(restored),
            Err(error) => RestoreReport::Failed(error),
        }
    })
    .map_err(ClipboardCallError)
}
