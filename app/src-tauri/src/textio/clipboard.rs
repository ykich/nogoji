//! The general pasteboard, reached from the flow's background thread.
//! Each method is one short hop to the main thread.

use std::time::Instant;

use tauri::AppHandle;

use super::millis;
use crate::log;
use crate::platform::macos::main_thread::{on_main, MainThreadError};
use crate::platform::macos::pasteboard::{self, PasteboardError, Restored, Snapshot};

/// Plain text read together with the changeCount it was read at.
pub struct TextRead {
    /// `None` when the pasteboard holds no plain text.
    pub text: Option<String>,
    pub change_count: isize,
}

/// A transient write that failed; the pasteboard may already be cleared.
pub struct WriteFailed {
    pub error: PasteboardError,
    /// changeCount right after the failed attempt.
    pub change_count: isize,
}

pub enum RestoreReport {
    Restored(Restored),
    /// Someone else wrote after us; their content is left alone.
    Skipped {
        current: isize,
        expected: isize,
    },
    Failed(PasteboardError),
}

#[derive(Clone)]
pub struct Clipboard {
    app: AppHandle,
}

impl Clipboard {
    pub fn new(app: &AppHandle) -> Self {
        Self { app: app.clone() }
    }

    pub fn change_count(&self) -> Result<isize, MainThreadError> {
        on_main(&self.app, |_| pasteboard::general().changeCount())
    }

    pub fn snapshot(&self) -> Result<Snapshot, MainThreadError> {
        on_main(&self.app, |_| {
            pasteboard::take_snapshot(&pasteboard::general())
        })
    }

    /// Text and changeCount are read in the same main-thread turn, so the
    /// text belongs to that changeCount.
    pub fn read_text(&self) -> Result<TextRead, MainThreadError> {
        on_main(&self.app, |_| {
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
        &self,
        text: String,
    ) -> Result<Result<isize, WriteFailed>, MainThreadError> {
        on_main(&self.app, move |_| {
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
        &self,
        snapshot: Snapshot,
        expected: isize,
    ) -> Result<RestoreReport, MainThreadError> {
        on_main(&self.app, move |_| {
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

    /// Restores and logs what happened. Used by the guard.
    pub fn restore_and_log(&self, snapshot: Snapshot, expected: isize) {
        let step = Instant::now();
        match self.restore_if_unchanged(snapshot, expected) {
            Ok(RestoreReport::Restored(restored)) => log::line(&format!(
                "restore ms={} change_count={} attempts={} types_without_data={} failed_types={:?}",
                millis(step.elapsed()),
                restored.change_count,
                restored.attempts,
                restored.types_without_data,
                restored.failed_types
            )),
            Ok(RestoreReport::Skipped { current, expected }) => log::line(&format!(
                "restore skipped: changeCount is {current}, expected {expected} (someone else wrote)"
            )),
            Ok(RestoreReport::Failed(error)) => log::line(&format!("restore FAILED: {error}")),
            Err(error) => log::line(&format!("restore FAILED: {error}")),
        }
    }
}
