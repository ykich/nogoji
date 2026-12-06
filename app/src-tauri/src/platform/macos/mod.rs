//! macOS calls: key events, the frontmost app, the focused element, the
//! pasteboard, placing the proofread window, and running work on the main
//! thread. Callers use the names re-exported here (as `platform::os::…`);
//! the submodules stay private, so `on_main` and the AppKit types cannot
//! leak out.
//!
//! # Threading
//!
//! The flow runs on a background thread (one per hotkey press); see
//! `crate::textio`. Each call below runs on this thread:
//!
//! | Call | Thread | Why |
//! |---|---|---|
//! | `NSPasteboard` (changeCount, read, write, restore) | main | AppKit; Apple documents no thread-safety guarantee for it, and `Retained<NSPasteboard>` is not `Send`. |
//! | `NSWorkspace.frontmostApplication`, `NSRunningApplication` activation, `NSApplication.yieldActivation…` | main | `NSApplication` is main-thread-only; `NSRunningApplication` properties only update while the main run loop turns, which it now does freely because the flow no longer blocks it. |
//! | `NSScreen`, `NSEvent.mouseLocation`, `NSWindow` frame (placing the window) | main | AppKit window and screen state. |
//! | `CGEventSource` key/flag state, `CGEvent` create/post | background | Core Graphics (Quartz Event Services) is plain C with no main-thread requirement in its documentation; the objc2 bindings ask for no `MainThreadMarker`. |
//! | `AXIsProcessTrusted`, `AXUIElement` (focused element, and the field kept from copy to paste) | background | Plain C, no main-thread requirement. |
//! | every `sleep` and poll loop | background | Never block the main thread. |
//!
//! Main-thread calls go through [`main_thread::on_main`], which only this
//! module can reach: one short closure per call, result sent back over a
//! channel. Data crossing threads is plain Rust (`String`, `Vec<u8>`,
//! `isize`); Objective-C objects never leave the main closure. That is why
//! [`pasteboard::Snapshot`] owns its bytes instead of holding `NSData` as
//! the spike did.

mod apps;
pub mod autostart;
pub mod clipboard;
mod focus;
pub mod fs;
pub mod hotkey;
mod keys;
mod linecopy;
mod main_thread;
mod pasteboard;
pub mod shell;
mod window;

pub use apps::{
    can_drive, frontmost, input_permitted, return_focus, Target, TargetRefusal, REFOCUS_TIMEOUT,
};
pub use clipboard::ClipboardCallError;
pub use focus::{focused_element, focused_field, loggable_role, same_field, FocusedField};
pub use keys::{send, wait_keys_released, KEY_RELEASE_TIMEOUT};
pub use main_thread::MainThreadError as CallError;
pub use pasteboard::{PasteboardError as ClipboardWriteError, Snapshot as ClipboardSnapshot};
pub use window::place_window;
