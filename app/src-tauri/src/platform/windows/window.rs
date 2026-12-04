//! Placing the proofread window: the displays and the mouse position come
//! from Tauri, the geometry from `crate::placement`, and the move from
//! `SetWindowPos`. Everything is in physical pixels of the virtual screen
//! (y grows downwards; centring does not care), except the stored size,
//! which is in the display's logical units.

use tauri::{AppHandle, Monitor, WebviewWindow};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
};

use super::CallError;
use crate::placement::{self, Point, Rect, Screen};
use crate::platform::PlaceError;
use crate::window_size::WindowSize;

/// Puts `window` on the display under the mouse pointer, centred in its
/// work area (the part the taskbar leaves), with the `stored` size
/// (shrunk if the display is smaller). Without a mouse position, the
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
    let mouse = app
        .cursor_position()
        .ok()
        .map(|at| Point { x: at.x, y: at.y });
    let Some(index) = placement::choose_screen(&screens, mouse, None) else {
        return Ok(None);
    };
    let scale = monitors[index].scale_factor();
    let (outer, client) = window_and_client(hwnd)?;
    // Measured at the window's current scale; the frame is drawn at the
    // target display's.
    let rescale = scale / window.scale_factor().unwrap_or(scale);
    let border = Border {
        width: rescaled(
            (outer.right - outer.left) - (client.right - client.left),
            rescale,
        ),
        height: rescaled(
            (outer.bottom - outer.top) - (client.bottom - client.top),
            rescale,
        ),
    };
    let frame = frame_on(screens[index].visible, scale, stored, border);
    // Twice: moving onto a display with another scale lets Windows (and
    // Tauri) rescale the window, so the second call sets the size again.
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
    Ok(Some(index))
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
}
