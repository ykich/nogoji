//! Puts the user's clipboard back on every exit path.

use super::clipboard::Clipboard;
use crate::log;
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
    pending: PendingRestore<ClipboardSnapshot>,
}

impl RestoreGuard {
    pub fn new(clipboard: Clipboard, snapshot: ClipboardSnapshot) -> Self {
        Self {
            clipboard,
            pending: PendingRestore::new(snapshot),
        }
    }

    /// Records the changeCount the pasteboard has because of this flow.
    pub fn expect(&mut self, change_count: ChangeCount) {
        self.pending.expect(change_count);
    }

    /// The changeCount recorded by `expect`, if any: where the clipboard
    /// stands because of this flow.
    pub fn expected(&self) -> Option<ChangeCount> {
        self.pending.expected()
    }

    pub fn clipboard(&self) -> &Clipboard {
        &self.clipboard
    }

    /// Leaves the clipboard as it is now (nogoji's fixed text) instead of
    /// putting the user's old content back: the snapshot is dropped, so the
    /// drop restores nothing.
    pub fn keep_clipboard(&mut self) {
        if self.pending.keep() {
            log::line("restore skipped: the fixed text stays on the clipboard");
        }
    }
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        if let Some((snapshot, expected)) = self.pending.take_restore() {
            self.clipboard.restore_and_log(snapshot, expected);
        }
    }
}

/// What the guard will put back, without the clipboard itself: plain data,
/// so the rules are tested without the OS. `S` is the snapshot.
struct PendingRestore<S> {
    snapshot: Option<S>,
    /// The changeCount we last saw or produced ourselves.
    expected_count: Option<ChangeCount>,
}

impl<S> PendingRestore<S> {
    fn new(snapshot: S) -> Self {
        Self {
            snapshot: Some(snapshot),
            expected_count: None,
        }
    }

    fn expect(&mut self, change_count: ChangeCount) {
        self.expected_count = Some(change_count);
    }

    fn expected(&self) -> Option<ChangeCount> {
        self.expected_count
    }

    /// Drops the snapshot; true if there was one to drop.
    fn keep(&mut self) -> bool {
        self.snapshot.take().is_some()
    }

    /// The snapshot and the changeCount to restore it against, once: only
    /// when the clipboard was changed (`expect`) and the snapshot was not
    /// dropped (`keep`).
    fn take_restore(&mut self) -> Option<(S, ChangeCount)> {
        match (self.snapshot.take(), self.expected_count) {
            (Some(snapshot), Some(expected)) => Some((snapshot, expected)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_clipboard_is_restored_once() {
        let mut pending = PendingRestore::new("old");
        pending.expect(7);
        assert_eq!(pending.take_restore(), Some(("old", 7)));
        assert_eq!(pending.take_restore(), None);
    }

    #[test]
    fn an_unchanged_clipboard_is_never_written() {
        let mut pending = PendingRestore::new("old");
        assert_eq!(pending.expected(), None);
        assert_eq!(pending.take_restore(), None);
    }

    #[test]
    fn a_kept_clipboard_is_not_restored() {
        let mut pending = PendingRestore::new("old");
        pending.expect(7);
        assert!(pending.keep());
        assert_eq!(pending.take_restore(), None);
        // Still knows where the clipboard stands; only the restore is gone.
        assert_eq!(pending.expected(), Some(7));
        assert!(!pending.keep(), "nothing left to drop");
    }

    #[test]
    fn keeping_before_the_write_still_restores_nothing_after_it() {
        let mut pending = PendingRestore::new("old");
        pending.keep();
        pending.expect(8);
        assert_eq!(pending.take_restore(), None);
    }
}
