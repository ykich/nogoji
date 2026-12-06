//! Text in and out of other apps: Cmd+C to read the selection, Cmd+V to
//! write it back, and the original clipboard restored afterwards.
//! Ported from spikes/textio (validated on the real machine in phase 2).
//!
//! # Threading
//!
//! The flow runs on a background thread (one per hotkey press), because it
//! sleeps and polls for up to several seconds and must not freeze the UI.
//!
//! Which OS call runs on which thread is listed in the OS module
//! (`crate::platform::os`; macOS: the table in `platform/macos/mod.rs`).
//!
//! # Privacy
//!
//! Text content is never logged. See `crate::log`.

pub mod capture;
pub mod clipboard;
pub mod field;
pub mod guard;
pub mod paste;
pub mod whole_field;

use crate::log;
use crate::platform::os::{self, Target};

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
    /// The OS said this app cannot be driven, at the start or right before
    /// a key (the focus may have moved meanwhile); that key was not sent.
    /// Told why.
    TargetRefused(crate::platform::os::TargetRefusal),
    /// The clipboard snapshot lost some data (too big, out of time, or a
    /// failed read), so the clipboard could not be put back whole. Stopped
    /// before Cmd+C, with the clipboard untouched. Told why
    /// ([`SNAPSHOT_INCOMPLETE_MESSAGE`]). Never on macOS.
    SnapshotIncomplete,
}

/// What the window says for [`Outcome::SnapshotIncomplete`]: why, then
/// what to do.
pub const SNAPSHOT_INCOMPLETE_MESSAGE: &str =
    "クリップボードの内容が大きすぎるか読み取れなかったため、元に戻せません。修正しませんでした。\
     別の短い文字をコピーしてから、もう一度お試しください。";

/// Asks the OS again, right before a key goes to `target`, whether it may
/// be driven: the focus can move after the first check (during the key
/// wait, or while the window is open). Logs a refusal with `stage`, never
/// text; logs nothing when allowed.
pub(crate) fn recheck_can_drive(target: &Target, stage: &str) -> Result<(), Outcome> {
    os::can_drive(target)
        .inspect_err(|refusal| log::line(&format!("can_drive refused {stage}: {refusal:?}")))
        .map_err(Outcome::TargetRefused)
}

/// What the window says when the OS refused the target right before Cmd+V:
/// that the paste stopped, then why (`refusal_text`, the refusal's own
/// message). Takes the text, not the refusal, so it is testable on every OS.
pub fn paste_refused_message(refusal_text: &str) -> String {
    format!("貼り付けを中止しました。{refusal_text}")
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
    /// Another app held the clipboard (never on macOS).
    ClipboardBusy,
    /// Another input field is in focus than at the copy (see `field`).
    FieldChanged,
    /// The input field in focus cannot be read now (see `field`).
    FieldUnknown,
}

impl PasteAbort {
    #[cfg(test)]
    pub const ALL: [PasteAbort; 10] = [
        Self::FocusNotReturned,
        Self::KeysHeld,
        Self::ClipboardChanged,
        Self::FrontmostChanged,
        Self::WriteFailed,
        Self::KeyPostFailed,
        Self::MainThread,
        Self::ClipboardBusy,
        Self::FieldChanged,
        Self::FieldUnknown,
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
            Self::ClipboardBusy => {
                "ほかのアプリがクリップボードを使っていたため、貼り付けを中止しました。"
            }
            Self::FieldChanged => {
                "入力欄が切り替わっていたため、貼り付けを中止しました。修正後の文章はクリップボードにあります。"
            }
            Self::FieldUnknown => {
                "入力欄を確かめられなかったため、貼り付けを中止しました。修正後の文章はクリップボードにあります。"
            }
        }
    }

    /// The fixed text stays on the clipboard instead of the user's old
    /// content: the paste stopped only because the field may be another
    /// one, so the user can paste it where it belongs.
    pub fn keeps_clipboard(self) -> bool {
        matches!(self, Self::FieldChanged | Self::FieldUnknown)
    }

    /// Whether a whole-field selection nogoji made may be undone (→) after
    /// this abort. Not when the field in focus may be another one: the key
    /// would land there.
    pub fn may_deselect(self) -> bool {
        !matches!(self, Self::FieldChanged | Self::FieldUnknown)
    }

    /// Why a paste stops when a clipboard call did not complete: another
    /// app held the clipboard (`busy`), or the call itself failed.
    pub fn clipboard_failed(busy: bool) -> Self {
        if busy {
            Self::ClipboardBusy
        } else {
            Self::MainThread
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

    #[test]
    fn a_field_abort_says_the_fixed_text_is_on_the_clipboard() {
        for abort in [PasteAbort::FieldChanged, PasteAbort::FieldUnknown] {
            assert!(PasteAbort::ALL.contains(&abort), "{abort:?}");
            let message = abort.message();
            assert!(
                message.ends_with("修正後の文章はクリップボードにあります。"),
                "{message}"
            );
            assert!(!message.contains('\n'), "{message}");
        }
    }

    #[test]
    fn only_a_field_abort_keeps_the_fixed_text_and_sends_no_key() {
        for abort in PasteAbort::ALL {
            let field = matches!(abort, PasteAbort::FieldChanged | PasteAbort::FieldUnknown);
            assert_eq!(abort.keeps_clipboard(), field, "{abort:?}");
            assert_eq!(abort.may_deselect(), !field, "{abort:?}");
        }
    }

    #[test]
    fn a_refusal_at_the_paste_says_the_paste_stopped_then_why() {
        let reason = "パスワードなどを入力する欄では修正しません。";
        let message = paste_refused_message(reason);
        assert!(message.starts_with("貼り付けを中止しました。"), "{message}");
        assert!(message.contains(reason), "{message}");
        assert!(!message.contains('\n'), "{message}");
        // Never mistaken for one of the paste-abort messages.
        for abort in PasteAbort::ALL {
            assert_ne!(message, abort.message());
        }
    }

    #[test]
    fn a_busy_clipboard_is_told_apart_from_a_failed_call_before_paste() {
        assert_eq!(
            PasteAbort::clipboard_failed(true),
            PasteAbort::ClipboardBusy
        );
        assert_eq!(PasteAbort::clipboard_failed(false), PasteAbort::MainThread);
        assert!(PasteAbort::ALL.contains(&PasteAbort::ClipboardBusy));
    }
}
