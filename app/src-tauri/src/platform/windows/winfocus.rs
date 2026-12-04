//! Win32's view of the focus in the target's GUI thread
//! (`GetGUIThreadInfo`), beside UI Automation's (`focus`): the caret, and
//! the window with keyboard focus. Only window classes and styles are
//! read, never text.

use std::mem::size_of;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetGUIThreadInfo, GetWindowLongPtrW, GetWindowThreadProcessId, ES_PASSWORD,
    GA_ROOT, GUITHREADINFO, GWL_STYLE,
};

use super::apps::class_name;
use super::focus::FocusUnknown;

/// How often, and how far apart, [`caret_in_soon`] looks for the caret.
const CARET_TRIES: u32 = 3;
const CARET_RETRY: Duration = Duration::from_millis(50);

/// The GUI state of the thread that owns `window`, or `None` when it
/// cannot be read (the window is gone).
fn thread_info(window: HWND) -> Option<GUITHREADINFO> {
    // SAFETY: plain queries; a stale handle gives thread 0, refused here.
    unsafe {
        let thread = GetWindowThreadProcessId(window, None);
        if thread == 0 {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &raw mut info).ok()?;
        Some(info)
    }
}

/// [`caret_in`], asked once, or for a program known to show its Win32
/// caret only now and then (LibreOffice: `patient`) up to [`CARET_TRIES`]
/// times [`CARET_RETRY`] apart.
pub(super) fn caret_in_soon(window: HWND, patient: bool) -> bool {
    let tries = if patient { CARET_TRIES } else { 1 };
    retry(tries, || caret_in(window), || sleep(CARET_RETRY))
}

/// Up to `tries` calls of `probe`, with `pause` between them; true at the
/// first true answer.
fn retry(tries: u32, mut probe: impl FnMut() -> bool, mut pause: impl FnMut()) -> bool {
    for attempt in 1..=tries {
        if probe() {
            return true;
        }
        if attempt < tries {
            pause();
        }
    }
    false
}

/// True when the thread of `window` shows a caret inside `window`.
fn caret_in(window: HWND) -> bool {
    let Some(info) = thread_info(window) else {
        return false;
    };
    // A caret window inside the target. (GUI_CARETBLINKING alone is not
    // enough: without the caret's window it cannot be placed.)
    // SAFETY: a plain query on a window handle (a stale one gives null).
    !info.hwndCaret.is_invalid() && unsafe { GetAncestor(info.hwndCaret, GA_ROOT) } == window
}

/// True when the window with keyboard focus in `window`'s thread is an
/// edit control with `ES_PASSWORD`. Catches password fields of programs
/// whose UI Automation support is missing: they report `IsPassword` false
/// rather than an error. A focus that cannot be read is [`FocusUnknown`].
pub(super) fn password_edit_focused(window: HWND) -> Result<bool, FocusUnknown> {
    let info = thread_info(window).ok_or(FocusUnknown)?;
    let focus = info.hwndFocus;
    if focus.is_invalid() {
        // No Win32 focus (a UWP app, a window drawn by itself).
        return Ok(false);
    }
    let class = class_name(focus).ok_or(FocusUnknown)?;
    if !is_edit_class(&class) {
        return Ok(false);
    }
    // SAFETY: a plain query; the style is a bit set (the high half unused).
    let style = unsafe { GetWindowLongPtrW(focus, GWL_STYLE) };
    Ok(style & ES_PASSWORD as isize != 0)
}

/// The Win32 edit controls, where `ES_PASSWORD` means a password field
/// (in other classes the same bit means something else).
fn is_edit_class(class: &str) -> bool {
    let class = class.to_ascii_lowercase();
    class == "edit" || class.starts_with("richedit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_edit_controls_are_checked_for_the_password_style() {
        for class in ["Edit", "RichEdit20W", "RICHEDIT50W", "RichEdit"] {
            assert!(is_edit_class(class), "{class}");
        }
        for class in ["Chrome_RenderWidgetHostHWND", "Button", "Notepad", "editor"] {
            assert!(!is_edit_class(class), "{class}");
        }
    }

    #[test]
    fn no_window_has_no_caret_and_an_unknown_focus() {
        assert!(!caret_in(HWND::default()));
        assert_eq!(password_edit_focused(HWND::default()), Err(FocusUnknown));
    }

    #[test]
    fn retry_stops_at_the_first_yes_and_pauses_only_between_tries() {
        let (mut probes, mut pauses) = (0, 0);
        assert!(!retry(
            CARET_TRIES,
            || {
                probes += 1;
                false
            },
            || pauses += 1
        ));
        assert_eq!((probes, pauses), (3, 2));
        let (mut probes, mut pauses) = (0, 0);
        assert!(retry(
            CARET_TRIES,
            || {
                probes += 1;
                probes == 2
            },
            || pauses += 1
        ));
        assert_eq!((probes, pauses), (2, 1));
        let (mut probes, mut pauses) = (0, 0);
        assert!(!retry(
            1,
            || {
                probes += 1;
                false
            },
            || pauses += 1
        ));
        assert_eq!((probes, pauses), (1, 0));
    }
}
