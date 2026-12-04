//! Puts the user's clipboard back on every exit path.

use super::clipboard::Clipboard;
use crate::platform::os::ClipboardSnapshot;
use crate::platform::ChangeCount;

/// Restores the snapshot when dropped, so every exit path (including a
/// panic) puts the user's clipboard back. Stays inert until `expect` is
/// called, i.e. until we know the pasteboard really changed; a pasteboard
/// that was never changed is never written to.
///
/// Dropped on the flow's background thread; the restore itself hops to the
/// main thread. If the app is quitting and the main thread no longer
/// answers, the failure is logged and the drop returns.
pub struct RestoreGuard {
    clipboard: Clipboard,
    snapshot: Option<ClipboardSnapshot>,
    /// The changeCount we last saw or produced ourselves.
    expected_count: Option<ChangeCount>,
}

impl RestoreGuard {
    pub fn new(clipboard: Clipboard, snapshot: ClipboardSnapshot) -> Self {
        Self {
            clipboard,
            snapshot: Some(snapshot),
            expected_count: None,
        }
    }

    /// Records the changeCount the pasteboard has because of this flow.
    pub fn expect(&mut self, change_count: ChangeCount) {
        self.expected_count = Some(change_count);
    }

    /// The changeCount recorded by `expect`, if any: where the clipboard
    /// stands because of this flow.
    pub fn expected(&self) -> Option<ChangeCount> {
        self.expected_count
    }

    pub fn clipboard(&self) -> &Clipboard {
        &self.clipboard
    }
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        if let (Some(snapshot), Some(expected)) = (self.snapshot.take(), self.expected_count) {
            self.clipboard.restore_and_log(snapshot, expected);
        }
    }
}
