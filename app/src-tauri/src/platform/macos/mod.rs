//! macOS calls: key events, the frontmost app, the focused element, the
//! pasteboard, and running work on the main thread. See `crate::textio` for
//! the threading rules.

pub mod apps;
pub mod clipboard;
pub mod focus;
pub mod keys;
pub mod main_thread;
pub mod pasteboard;
pub mod window;
