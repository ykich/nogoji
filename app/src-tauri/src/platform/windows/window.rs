//! Placing the proofread window: the displays and the mouse position come
//! from Tauri, the caret from the foreground window's GUI thread
//! (`winfocus`), the geometry from `crate::placement` and below, and the
//! move from `SetWindowPos`. Everything is in physical pixels of the
//! virtual screen (y grows downwards; a display left of or above the
//! primary one has negative coordinates), except the stored size, which
//! is in the display's logical units. nogoji is per-monitor DPI aware, so
//! Windows hands it physical pixels on every display.

use tauri::{AppHandle, Monitor, WebviewWindow};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
};

use super::apps::last_target_window;
use super::winfocus::target_caret;
use super::CallError;
use crate::placement::{self, Point, Rect, Screen};
use crate::platform::PlaceError;
use crate::window_size::WindowSize;

/// Puts `window` with the `stored` size (shrunk if the display is
/// smaller) next to the caret of the last other program's window nogoji
/// saw in front (usually the flow's target; see `apps::LAST_TARGET`), when
/// it is still in front, just below its
/// line (above when there is no room), inside the work area (the part the
/// taskbar leaves) of the caret's display. Without a caret (browsers,
/// Electron and other programs that draw their own, or the user has
/// switched to another window meanwhile), on the display under the mouse
/// pointer, centred in its work area; without a mouse position, the
/// primary display. `Ok(Some(index))`: the display used (the primary is
/// 0); `Ok(None)`: no display found, the window was left where it was.
pub fn place_window(
    app: &AppHandle,
    window: &WebviewWindow,
    stored: Option<WindowSize>,
) -> Result<Option<usize>, PlaceError> {
    let hwnd = HWND(window.hwnd().map_err(PlaceError::NoNativeWindow)?.0);
    let monitors = primary_first(app)?;
    let screens: Vec<Screen> = monitors.iter().map(screen_of).collect();
    let caret = caret_on_a_display(&screens);
    let mouse = app
        .cursor_position()
        .ok()
        .map(|at| Point { x: at.x, y: at.y });
    let Some(index) =
        placement::choose_screen(&screens, caret.as_ref().map(caret_point).or(mouse), None)
    else {
        return Ok(None);
    };
    let scale = monitors[index].scale_factor();
    // Measured at the window's current scale; the frame is drawn at the
    // target display's.
    let border = border_of(hwnd, scale / window.scale_factor().unwrap_or(scale))?;
    let centred = frame_on(screens[index].visible, scale, stored, border);
    let frame = caret
        .and_then(|caret| near_caret(work_of(&screens[index]), caret, centred, gap(scale)))
        .unwrap_or(centred);
    move_to(hwnd, frame)?;
    Ok(Some(index))
}

/// The caret of the last other program's window seen in front, when it
/// lies wholly on one display (a hidden caret can sit at an odd place).
fn caret_on_a_display(screens: &[Screen]) -> Option<RECT> {
    target_caret(last_target_window())
        .filter(|caret| screens.iter().any(|screen| holds_caret(screen, caret)))
}

/// `caret` lies wholly on `screen` (so it is no taller than the display).
fn holds_caret(screen: &Screen, caret: &RECT) -> bool {
    let frame = screen.frame;
    f64::from(caret.left) >= frame.x
        && f64::from(caret.top) >= frame.y
        && f64::from(caret.right) <= frame.x + frame.width
        && f64::from(caret.bottom) <= frame.y + frame.height
}

/// The window's frame beyond its client area, scaled by `rescale`.
fn border_of(hwnd: HWND, rescale: f64) -> Result<Border, PlaceError> {
    let (outer, client) = window_and_client(hwnd)?;
    Ok(Border {
        width: rescaled(
            (outer.right - outer.left) - (client.right - client.left),
            rescale,
        ),
        height: rescaled(
            (outer.bottom - outer.top) - (client.bottom - client.top),
            rescale,
        ),
    })
}

/// Moves and sizes the window. Twice: moving onto a display with another
/// scale lets Windows (and Tauri) rescale the window, so the second call
/// sets the size again.
fn move_to(hwnd: HWND, frame: Frame) -> Result<(), PlaceError> {
    for _ in 0..2 {
        // SAFETY: the window lives as long as the app; plain move and size.
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                frame.x,
                frame.y,
                frame.width,
                frame.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|error| call_failed("SetWindowPos", &error))?;
    }
    Ok(())
}

/// Size of the window's frame beyond its client area, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Border {
    width: i32,
    height: i32,
}

fn rescaled(pixels: i32, factor: f64) -> i32 {
    (f64::from(pixels) * factor).round() as i32
}

/// The window rectangle to set, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frame {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

/// The outer rectangle for a client area of the stored size on `visible`
/// (physical), centred. `placement::place` works in logical units with the
/// frame's height above the client area as `chrome`.
fn frame_on(visible: Rect, scale: f64, stored: Option<WindowSize>, border: Border) -> Frame {
    let logical = Rect {
        x: 0.0,
        y: 0.0,
        width: visible.width / scale,
        height: visible.height / scale,
    };
    let chrome = f64::from(border.height) / scale;
    let (content, _frame) = placement::place(logical, stored, chrome);
    let width = (content.width * scale).round() + f64::from(border.width);
    let height = (content.height * scale).round() + f64::from(border.height);
    let width = width.min(visible.width);
    let height = height.min(visible.height);
    Frame {
        x: (visible.x + (visible.width - width) / 2.0).round() as i32,
        y: (visible.y + (visible.height - height) / 2.0).round() as i32,
        width: width as i32,
        height: height as i32,
    }
}

/// Space between the caret's line and the window, in logical pixels.
const CARET_GAP: f64 = 8.0;

fn gap(scale: f64) -> i32 {
    (CARET_GAP * scale).round() as i32
}

/// Where the caret is, for choosing the display: its top-left corner.
fn caret_point(caret: &RECT) -> Point {
    Point {
        x: f64::from(caret.left),
        y: f64::from(caret.top),
    }
}

/// The work area in whole pixels.
fn work_of(screen: &Screen) -> RECT {
    let visible = screen.visible;
    RECT {
        left: visible.x.round() as i32,
        top: visible.y.round() as i32,
        right: (visible.x + visible.width).round() as i32,
        bottom: (visible.y + visible.height).round() as i32,
    }
}

/// `sized` (already fitting `work`) moved next to the caret: its left
/// edge at the caret, `gap` below the caret's line, or above it when
/// there is no room below; kept inside `work` sideways. `None` when it
/// fits neither below nor above (it then stays centred, so it never
/// covers the caret's line by being pushed onto it), or when the numbers
/// overflow.
fn near_caret(work: RECT, caret: RECT, sized: Frame, gap: i32) -> Option<Frame> {
    let below = caret.bottom.checked_add(gap)?;
    let above = caret.top.checked_sub(gap)?.checked_sub(sized.height)?;
    let y = if below.checked_add(sized.height)? <= work.bottom {
        below
    } else if above >= work.top {
        above
    } else {
        return None;
    };
    let x = caret
        .left
        .min(work.right.checked_sub(sized.width)?)
        .max(work.left);
    Some(Frame { x, y, ..sized })
}

/// The displays, the primary one first (as `placement` expects).
fn primary_first(app: &AppHandle) -> Result<Vec<Monitor>, PlaceError> {
    let mut monitors = app
        .available_monitors()
        .map_err(|error| PlaceError::Call(CallError::Window(error.to_string())))?;
    if let Ok(Some(primary)) = app.primary_monitor() {
        if let Some(at) = monitors.iter().position(|monitor| {
            monitor.position() == primary.position() && monitor.size() == primary.size()
        }) {
            monitors.swap(0, at);
        }
    }
    Ok(monitors)
}

fn screen_of(monitor: &Monitor) -> Screen {
    let work = monitor.work_area();
    Screen {
        frame: Rect {
            x: f64::from(monitor.position().x),
            y: f64::from(monitor.position().y),
            width: f64::from(monitor.size().width),
            height: f64::from(monitor.size().height),
        },
        visible: Rect {
            x: f64::from(work.position.x),
            y: f64::from(work.position.y),
            width: f64::from(work.size.width),
            height: f64::from(work.size.height),
        },
    }
}

fn window_and_client(hwnd: HWND) -> Result<(RECT, RECT), PlaceError> {
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SAFETY: valid out-pointers; the window lives as long as the app.
    unsafe {
        GetWindowRect(hwnd, &raw mut outer).map_err(|e| call_failed("GetWindowRect", &e))?;
        GetClientRect(hwnd, &raw mut client).map_err(|e| call_failed("GetClientRect", &e))?;
    }
    Ok((outer, client))
}

fn call_failed(what: &str, error: &windows::core::Error) -> PlaceError {
    PlaceError::Call(CallError::Window(format!("{what}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        x: 1920.0,
        y: 0.0,
        width: 2560.0,
        height: 1400.0,
    };
    const BORDER: Border = Border {
        width: 16,
        height: 47,
    };

    #[test]
    fn the_stored_size_is_scaled_and_the_frame_centred_in_the_work_area() {
        let stored = WindowSize {
            width: 800.0,
            height: 500.0,
        };
        let frame = frame_on(WORK, 1.5, Some(stored), BORDER);
        assert_eq!(frame.width, 1200 + 16);
        assert_eq!(frame.height, 750 + 47);
        assert_eq!(frame.x, 1920 + (2560 - 1216) / 2);
        assert_eq!(frame.y, (1400 - 797) / 2 + 1);
    }

    #[test]
    fn a_size_too_big_for_the_display_still_fits() {
        let stored = WindowSize {
            width: 5000.0,
            height: 5000.0,
        };
        let frame = frame_on(WORK, 1.0, Some(stored), BORDER);
        assert!(frame.width <= 2560 && frame.height <= 1400, "{frame:?}");
        assert!(frame.x >= 1920 && frame.y >= 0, "{frame:?}");
    }

    /// A display left of and above the primary one: negative coordinates.
    const LEFT_WORK: RECT = RECT {
        left: -1920,
        top: -300,
        right: 0,
        bottom: 732,
    };
    const SIZED: Frame = Frame {
        x: -1500,
        y: -100,
        width: 800,
        height: 500,
    };

    fn caret(left: i32, top: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + 2,
            bottom: top + 20,
        }
    }

    #[test]
    fn the_window_goes_below_the_caret_line_and_keeps_its_size() {
        let frame = near_caret(LEFT_WORK, caret(-1800, -250), SIZED, 12);
        assert_eq!(
            frame,
            Some(Frame {
                x: -1800,
                y: -250 + 20 + 12,
                ..SIZED
            })
        );
    }

    #[test]
    fn without_room_below_it_goes_above_and_stays_inside_sideways() {
        let frame = near_caret(LEFT_WORK, caret(-100, 600), SIZED, 12).expect("placed");
        assert_eq!(frame.y, 600 - 12 - 500);
        // Pushed left so its right edge stays on the display.
        assert_eq!(frame.x, -800);
        assert_eq!((frame.width, frame.height), (800, 500));
    }

    #[test]
    fn with_room_neither_below_nor_above_it_stays_centred() {
        let tall = Frame {
            height: 700,
            ..SIZED
        };
        assert_eq!(near_caret(LEFT_WORK, caret(-1000, 200), tall, 12), None);
    }

    #[test]
    fn numbers_that_would_overflow_leave_it_centred() {
        let far = RECT {
            left: 0,
            top: i32::MAX - 10,
            right: 2,
            bottom: i32::MAX,
        };
        assert_eq!(near_caret(LEFT_WORK, far, SIZED, 12), None);
        let low = RECT {
            left: 0,
            top: i32::MIN + 5,
            right: 2,
            bottom: i32::MIN + 25,
        };
        assert_eq!(near_caret(LEFT_WORK, low, SIZED, 12), None);
    }

    #[test]
    fn only_a_caret_wholly_on_the_display_counts() {
        let screen = Screen {
            frame: Rect {
                x: -1920.0,
                y: -300.0,
                width: 1920.0,
                height: 1080.0,
            },
            visible: WORK,
        };
        assert!(holds_caret(&screen, &caret(-1800, -250)));
        // Its bottom below the display.
        assert!(!holds_caret(&screen, &caret(-1800, 770)));
        // Across the right edge.
        assert!(!holds_caret(&screen, &caret(-1, 0)));
        let tall = RECT {
            left: -1800,
            top: -300,
            right: -1798,
            bottom: 900,
        };
        assert!(!holds_caret(&screen, &tall));
    }

    #[test]
    fn the_gap_follows_the_display_scale() {
        assert_eq!(gap(1.0), 8);
        assert_eq!(gap(1.5), 12);
        assert_eq!(gap(2.25), 18);
    }
}
