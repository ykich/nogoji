//! Placing the proofread window: the display list, the mouse position and
//! the frame come from AppKit on the main thread; the geometry is decided
//! by `crate::placement`.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use tauri::{AppHandle, WebviewWindow};

use super::main_thread::on_main;
use crate::placement::{self, Point, Rect, Screen};
use crate::platform::PlaceError;
use crate::window_size::WindowSize;

/// Puts `window` on the display under the mouse pointer, centred, with the
/// `stored` size (shrunk if the display is smaller). Falls back to AppKit's
/// main screen (the one with the focused window), then to the primary
/// display. `Ok(Some(index))`: the display used; `Ok(None)`: no display
/// found, the window was left where it was.
pub fn place_window(
    app: &AppHandle,
    window: &WebviewWindow,
    stored: Option<WindowSize>,
) -> Result<Option<usize>, PlaceError> {
    let pointer = match window.ns_window() {
        Ok(pointer) => pointer as usize,
        Err(error) => return Err(PlaceError::NoNativeWindow(error)),
    };
    on_main(app, move |mtm| place_native_window(mtm, pointer, stored)).map_err(PlaceError::Call)
}

/// Main thread only. Returns the index of the display used.
fn place_native_window(
    mtm: MainThreadMarker,
    pointer: usize,
    stored: Option<WindowSize>,
) -> Option<usize> {
    let screens: Vec<Screen> = NSScreen::screens(mtm)
        .iter()
        .map(|screen| Screen {
            frame: to_rect(screen.frame()),
            visible: to_rect(screen.visibleFrame()),
        })
        .collect();
    let main = NSScreen::mainScreen(mtm).and_then(|main| {
        let frame = to_rect(main.frame());
        screens.iter().position(|screen| screen.frame == frame)
    });
    let mouse = NSEvent::mouseLocation();
    let index = placement::choose_screen(
        &screens,
        Some(Point {
            x: mouse.x,
            y: mouse.y,
        }),
        main,
    )?;
    // SAFETY: `pointer` is the NSWindow of the proofread window, which lives
    // as long as the app (it is only ever hidden, never closed), and this
    // runs on the main thread.
    let ns_window: &NSWindow = unsafe { &*(pointer as *const NSWindow) };
    let current = ns_window.frame();
    let chrome = current.size.height - ns_window.contentRectForFrameRect(current).size.height;
    let (_content, frame) = placement::place(screens[index].visible, stored, chrome);
    let rect = NSRect::new(
        NSPoint::new(frame.x, frame.y),
        NSSize::new(frame.width, frame.height),
    );
    ns_window.setFrame_display(rect, true);
    Some(index)
}

fn to_rect(rect: NSRect) -> Rect {
    Rect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}
