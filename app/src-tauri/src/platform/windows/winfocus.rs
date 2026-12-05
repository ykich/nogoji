//! Win32's view of the focus in the target's GUI thread
//! (`GetGUIThreadInfo`), beside UI Automation's (`focus`): the caret, and
//! the window with keyboard focus. Only window classes and styles are
//! read, never text.

use std::mem::size_of;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{
    GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForWindow,
    GetWindowDpiAwarenessContext, DPI_AWARENESS_PER_MONITOR_AWARE, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongPtrW,
    GetWindowThreadProcessId, ES_PASSWORD, GA_ROOT, GUITHREADINFO, GWL_STYLE,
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

/// The caret of `target` (a top-level window), in screen pixels, when it
/// is still the window in front and shows one (its own Win32 caret:
/// classic edit controls, Notepad, Office; browsers and Electron show
/// none). `None` once the user has switched to another window.
pub(super) fn target_caret(target: HWND) -> Option<RECT> {
    // SAFETY: plain queries; a stale or null handle gives null or 0.
    unsafe {
        let window = GetAncestor(GetForegroundWindow(), GA_ROOT);
        let mut pid = 0;
        if window.is_invalid()
            || window != target
            || GetWindowThreadProcessId(window, Some(&raw mut pid)) == 0
            || pid == std::process::id()
        {
            return None;
        }
        let info = thread_info(window)?;
        let caret = info.hwndCaret;
        if caret.is_invalid()
            || GetAncestor(caret, GA_ROOT) != window
            || !has_size(&info.rcCaret)
            || !in_physical_pixels(caret)
        {
            return None;
        }
        let rect = info.rcCaret;
        // Client coordinates of the caret's window to screen ones.
        let mut top_left = POINT {
            x: rect.left,
            y: rect.top,
        };
        let mut bottom_right = POINT {
            x: rect.right,
            y: rect.bottom,
        };
        if !ClientToScreen(caret, &raw mut top_left).as_bool()
            || !ClientToScreen(caret, &raw mut bottom_right).as_bool()
        {
            return None;
        }
        Some(corners_to_rect(top_left, bottom_right))
    }
}

/// The rectangle two opposite corners span. A right-to-left window
/// (`WS_EX_LAYOUTRTL`) swaps left and right on the way to the screen.
fn corners_to_rect(a: POINT, b: POINT) -> RECT {
    RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    }
}

/// A caret with a height (its width may be 0); an empty rectangle is a
/// caret that was hidden or never placed.
fn has_size(caret: &RECT) -> bool {
    caret.bottom > caret.top && caret.right >= caret.left
}

/// `window`'s client coordinates are its display's physical pixels: it is
/// per-monitor DPI aware, or its DPI is its display's (Windows does not
/// scale it). Otherwise its caret would be in scaled units and is not used.
fn in_physical_pixels(window: HWND) -> bool {
    // SAFETY: plain queries (a stale handle gives an unaware context and
    // DPI 0); the out-pointers are valid locals.
    unsafe {
        let awareness = GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(window));
        if awareness == DPI_AWARENESS_PER_MONITOR_AWARE {
            return true;
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut unused) = (0, 0);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut unused).is_ok()
            && dpi != 0
            && GetDpiForWindow(window) == dpi
    }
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
    fn a_mirrored_caret_still_spans_left_to_right() {
        let point = |x, y| POINT { x, y };
        let rect = corners_to_rect(point(110, 20), point(100, 40));
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (100, 20, 110, 40)
        );
    }

    #[test]
    fn no_target_has_no_caret() {
        assert_eq!(target_caret(HWND::default()), None);
    }

    #[test]
    fn an_empty_caret_rectangle_is_no_caret() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        assert!(has_size(&rect(10, 20, 12, 40)));
        assert!(has_size(&rect(10, 20, 10, 40)));
        assert!(!has_size(&rect(0, 0, 0, 0)));
        assert!(!has_size(&rect(10, 20, 12, 20)));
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
