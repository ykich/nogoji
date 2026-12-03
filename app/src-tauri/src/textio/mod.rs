//! Text in and out of other apps: Cmd+C to read the selection, Cmd+V to
//! write it back, and the original clipboard restored afterwards.
//! Ported from spikes/textio (validated on the real machine in phase 2).
//!
//! # Threading
//!
//! The flow runs on a background thread (one per hotkey press), because it
//! sleeps and polls for up to several seconds and must not freeze the UI.
//!
//! | Call | Thread | Why |
//! |---|---|---|
//! | `NSPasteboard` (changeCount, read, write, restore) | main | AppKit; Apple documents no thread-safety guarantee for it, and `Retained<NSPasteboard>` is not `Send`. |
//! | `NSWorkspace.frontmostApplication`, `NSRunningApplication` activation, `NSApplication.yieldActivation…` | main | `NSApplication` is main-thread-only; `NSRunningApplication` properties only update while the main run loop turns, which it now does freely because the flow no longer blocks it. |
//! | `CGEventSource` key/flag state, `CGEvent` create/post | background | Core Graphics (Quartz Event Services) is plain C with no main-thread requirement in its documentation; the objc2 bindings ask for no `MainThreadMarker`. |
//! | `AXIsProcessTrusted` | background | Plain C query, no main-thread requirement. |
//! | every `sleep` and poll loop | background | Never block the main thread. |
//!
//! Main-thread calls go through [`main_thread::on_main`]: one short closure
//! per call, result sent back over a channel. Data crossing threads is plain
//! Rust (`String`, `Vec<u8>`, `isize`); Objective-C objects never leave the
//! main closure. That is why [`pasteboard::Snapshot`] owns its bytes instead
//! of holding `NSData` as the spike did.
//!
//! [`main_thread::on_main`]: crate::platform::macos::main_thread::on_main
//! [`pasteboard::Snapshot`]: crate::platform::macos::pasteboard::Snapshot
//!
//! # Privacy
//!
//! Text content is never logged. See `crate::log`.

pub mod capture;
pub mod clipboard;
pub mod guard;
pub mod paste;
pub mod whole_field;

/// How one flow ended. Logged as `outcome=...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    NoSelection,
    NonTextSelection,
    Unchanged,
    Cancelled,
    Pasted,
    Aborted(&'static str),
    /// Enter was pressed but nothing was pasted; the user is told why.
    PasteAborted(PasteAbort),
    /// Nothing was selected and the whole field was not taken; told why.
    WholeFieldRefused(crate::select_all::Refusal),
    /// The OS said this app cannot be driven; nothing was copied. Told why.
    TargetRefused(crate::platform::os::apps::TargetRefusal),
}

/// Why a confirmed paste was dropped. Each has a short Japanese message for
/// the window; none of them carries text content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteAbort {
    FocusNotReturned,
    KeysHeld,
    ClipboardChanged,
    FrontmostChanged,
    WriteFailed,
    KeyPostFailed,
    MainThread,
}

impl PasteAbort {
    #[cfg(test)]
    pub const ALL: [PasteAbort; 7] = [
        Self::FocusNotReturned,
        Self::KeysHeld,
        Self::ClipboardChanged,
        Self::FrontmostChanged,
        Self::WriteFailed,
        Self::KeyPostFailed,
        Self::MainThread,
    ];

    pub fn message(self) -> &'static str {
        match self {
            Self::FocusNotReturned => "元のアプリに戻れなかったため、貼り付けを中止しました。",
            Self::KeysHeld => "キーが押されたままだったため、貼り付けを中止しました。",
            Self::ClipboardChanged => {
                "ウィンドウを開いている間にクリップボードが変わったため、貼り付けを中止しました。"
            }
            Self::FrontmostChanged => {
                "貼り付ける直前に別のアプリが前面に来たため、貼り付けを中止しました。"
            }
            Self::WriteFailed => "クリップボードに書き込めなかったため、貼り付けを中止しました。",
            Self::KeyPostFailed => "貼り付けのキー操作を送れなかったため、貼り付けを中止しました。",
            Self::MainThread => "内部の処理が応答しなかったため、貼り付けを中止しました。",
        }
    }
}

pub(crate) fn millis(duration: std::time::Duration) -> u128 {
    duration.as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_paste_abort_has_its_own_japanese_message() {
        let messages: Vec<&str> = PasteAbort::ALL
            .iter()
            .map(|abort| abort.message())
            .collect();
        for message in &messages {
            assert!(message.contains("貼り付けを中止しました"), "{message}");
        }
        let mut unique = messages.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), messages.len());
    }
}
