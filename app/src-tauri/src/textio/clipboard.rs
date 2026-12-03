//! The clipboard, reached from the flow's background thread. Each method is
//! one call into `platform::os::clipboard` (one short hop to the main
//! thread on macOS).

use std::time::Instant;

use tauri::AppHandle;

use super::millis;
use crate::log;
use crate::platform::os::clipboard;
use crate::platform::os::main_thread::MainThreadError;
use crate::platform::os::pasteboard::Snapshot;
use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

#[derive(Clone)]
pub struct Clipboard {
    app: AppHandle,
}

impl Clipboard {
    pub fn new(app: &AppHandle) -> Self {
        Self { app: app.clone() }
    }

    pub fn change_count(&self) -> Result<ChangeCount, MainThreadError> {
        clipboard::change_count(&self.app)
    }

    pub fn snapshot(&self) -> Result<Snapshot, MainThreadError> {
        clipboard::snapshot(&self.app)
    }

    /// The text belongs to the change count read with it.
    pub fn read_text(&self) -> Result<TextRead, MainThreadError> {
        clipboard::read_text(&self.app)
    }

    /// Writes `text` with the clipboard-history opt-out markers.
    /// Returns the new change count.
    pub fn write_transient(
        &self,
        text: String,
    ) -> Result<Result<ChangeCount, WriteFailed>, MainThreadError> {
        clipboard::write_transient(&self.app, text)
    }

    /// Puts the snapshot back, unless something else wrote to the clipboard
    /// since `expected` (then the newer content wins).
    pub fn restore_if_unchanged(
        &self,
        snapshot: Snapshot,
        expected: ChangeCount,
    ) -> Result<RestoreReport, MainThreadError> {
        clipboard::restore_if_unchanged(&self.app, snapshot, expected)
    }

    /// Restores and logs what happened. Used by the guard.
    pub fn restore_and_log(&self, snapshot: Snapshot, expected: ChangeCount) {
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
