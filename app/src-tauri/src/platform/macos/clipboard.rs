//! The general pasteboard, reached from the flow's background thread.
//! Each function is exactly one short hop to the main thread: what must be
//! read or decided together (text and changeCount, the check and the
//! restore, a failed write and the changeCount after it) happens in that
//! one turn.

use tauri::AppHandle;

use super::main_thread::{on_main, MainThreadError};
use super::pasteboard::{self, Snapshot};
use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

pub fn change_count(app: &AppHandle) -> Result<ChangeCount, MainThreadError> {
    on_main(app, |_| pasteboard::general().changeCount())
}

pub fn snapshot(app: &AppHandle) -> Result<Snapshot, MainThreadError> {
    on_main(app, |_| pasteboard::take_snapshot(&pasteboard::general()))
}

/// Text and changeCount are read in the same main-thread turn, so the
/// text belongs to that changeCount.
pub fn read_text(app: &AppHandle) -> Result<TextRead, MainThreadError> {
    on_main(app, |_| {
        let general = pasteboard::general();
        TextRead {
            text: pasteboard::read_string(&general),
            change_count: general.changeCount(),
        }
    })
}

/// Writes `text` with the clipboard-history opt-out markers.
/// Returns the new changeCount.
pub fn write_transient(
    app: &AppHandle,
    text: String,
) -> Result<Result<ChangeCount, WriteFailed>, MainThreadError> {
    on_main(app, move |_| {
        let general = pasteboard::general();
        pasteboard::write_transient_string(&general, &text).map_err(|error| WriteFailed {
            error,
            change_count: general.changeCount(),
        })
    })
}

/// Puts the snapshot back, unless something else wrote to the pasteboard
/// since `expected` (then the newer content wins). The check and the
/// write happen in one main-thread turn.
pub fn restore_if_unchanged(
    app: &AppHandle,
    snapshot: Snapshot,
    expected: ChangeCount,
) -> Result<RestoreReport, MainThreadError> {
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
}
