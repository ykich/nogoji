//! Where the proofread window appears: on the display under the mouse,
//! centred in that display's visible area. Pure: no AppKit here.
//!
//! All rectangles are in AppKit screen coordinates: points, origin at the
//! bottom-left of the primary display, y growing upwards. Displays left of
//! or below the primary one have negative coordinates.

use crate::window_size::{self, WindowSize};

/// AppKit lists the primary display (the one with the menu bar) first.
const PRIMARY_INDEX: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// Half-open on the far edges, so a point on the border between two
    /// displays belongs to exactly one.
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x
            && point.x < self.x + self.width
            && point.y >= self.y
            && point.y < self.y + self.height
    }

    /// Distance from `point` to the nearest point of the rectangle (0 inside
    /// or on the edges).
    pub fn distance_to(&self, point: Point) -> f64 {
        let dx = (self.x - point.x)
            .max(point.x - (self.x + self.width))
            .max(0.0);
        let dy = (self.y - point.y)
            .max(point.y - (self.y + self.height))
            .max(0.0);
        dx.hypot(dy)
    }
}

/// One display: its whole frame, and the part not covered by the menu bar
/// and the Dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub frame: Rect,
    pub visible: Rect,
}

/// The display under `mouse` (or nearest to it); without a mouse position,
/// `fallback` (AppKit's main screen, the one with the focused window); else
/// the first (primary) display. `None` only when there are no displays.
pub fn choose_screen(
    screens: &[Screen],
    mouse: Option<Point>,
    fallback: Option<usize>,
) -> Option<usize> {
    if screens.is_empty() {
        return None;
    }
    if let Some(mouse) = mouse {
        // Inside a display, or else the nearest one: the far edges are not
        // part of any frame, so a mouse on the outermost top or right edge
        // is inside none.
        return nearest(screens, mouse);
    }
    fallback
        .filter(|index| *index < screens.len())
        .or(Some(PRIMARY_INDEX))
}

/// The display containing `point`, or the one closest to it.
fn nearest(screens: &[Screen], point: Point) -> Option<usize> {
    if let Some(inside) = screens
        .iter()
        .position(|screen| screen.frame.contains(point))
    {
        return Some(inside);
    }
    screens
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            a.frame
                .distance_to(point)
                .total_cmp(&b.frame.distance_to(point))
        })
        .map(|(index, _)| index)
}

/// The window's content size and its frame on `visible`. `chrome_height` is
/// the title bar (frame height minus content height). The size follows the
/// window-size rule (stored size, or 70 % of the width), then shrinks so the
/// whole frame fits; the frame is centred.
pub fn place(visible: Rect, stored: Option<WindowSize>, chrome_height: f64) -> (WindowSize, Rect) {
    let room = WindowSize {
        width: visible.width,
        height: (visible.height - chrome_height).max(0.0),
    };
    let size = window_size::initial_size(stored, room);
    let frame_width = size.width.min(visible.width);
    let frame_height = (size.height + chrome_height).min(visible.height);
    let content = WindowSize {
        width: frame_width,
        height: frame_height - chrome_height,
    };
    let frame = Rect {
        x: visible.x + (visible.width - frame_width) / 2.0,
        y: visible.y + (visible.height - frame_height) / 2.0,
        width: frame_width,
        height: frame_height,
    };
    (content, frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: Screen = Screen {
        frame: Rect {
            x: 0.0,
            y: 0.0,
            width: 1728.0,
            height: 1117.0,
        },
        visible: Rect {
            x: 0.0,
            y: 70.0,
            width: 1728.0,
            height: 1014.0,
        },
    };
    /// Left of the primary display, a little lower: negative x and y.
    const LEFT: Screen = Screen {
        frame: Rect {
            x: -2560.0,
            y: -200.0,
            width: 2560.0,
            height: 1440.0,
        },
        visible: Rect {
            x: -2560.0,
            y: -200.0,
            width: 2560.0,
            height: 1415.0,
        },
    };
    /// Above the primary display.
    const ABOVE: Screen = Screen {
        frame: Rect {
            x: 0.0,
            y: 1117.0,
            width: 1920.0,
            height: 1080.0,
        },
        visible: Rect {
            x: 0.0,
            y: 1117.0,
            width: 1920.0,
            height: 1055.0,
        },
    };
    const SCREENS: [Screen; 3] = [PRIMARY, LEFT, ABOVE];
    const CHROME: f64 = 28.0;

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn the_display_under_the_mouse_is_chosen() {
        assert_eq!(
            choose_screen(&SCREENS, Some(point(100.0, 100.0)), Some(0)),
            Some(0)
        );
        assert_eq!(
            choose_screen(&SCREENS, Some(point(-10.0, 500.0)), Some(0)),
            Some(1)
        );
        assert_eq!(
            choose_screen(&SCREENS, Some(point(-2560.0, -200.0)), Some(0)),
            Some(1)
        );
        assert_eq!(
            choose_screen(&SCREENS, Some(point(50.0, 2000.0)), Some(0)),
            Some(2)
        );
    }

    #[test]
    fn a_point_on_a_shared_edge_belongs_to_one_display() {
        // x = 0 is the primary's left edge and the left display's right edge.
        assert_eq!(
            choose_screen(&SCREENS, Some(point(0.0, 300.0)), None),
            Some(0)
        );
        // y = 1117 is the primary's top and the upper display's bottom.
        assert_eq!(
            choose_screen(&SCREENS, Some(point(10.0, 1117.0)), None),
            Some(2)
        );
    }

    #[test]
    fn the_top_and_right_edges_of_the_outermost_displays_still_count() {
        // y == maxY of the upper display: on its top edge, inside no frame.
        assert_eq!(
            choose_screen(&SCREENS, Some(point(100.0, 1117.0 + 1080.0)), Some(0)),
            Some(2)
        );
        // x == maxX of the primary display (nothing to its right).
        assert_eq!(
            choose_screen(&SCREENS, Some(point(1728.0, 500.0)), Some(2)),
            Some(0)
        );
    }

    #[test]
    fn a_mouse_outside_every_display_picks_the_nearest_one() {
        // Right of the upper display's right edge, above the primary.
        assert_eq!(
            choose_screen(&SCREENS, Some(point(1950.0, 1500.0)), Some(1)),
            Some(2)
        );
        // Far left, at the left display's height.
        assert_eq!(
            choose_screen(&SCREENS, Some(point(-4000.0, 0.0)), Some(0)),
            Some(1)
        );
    }

    #[test]
    fn without_a_usable_mouse_position_the_fallback_then_the_primary_is_used() {
        assert_eq!(choose_screen(&SCREENS, None, Some(2)), Some(2));
        assert_eq!(choose_screen(&SCREENS, None, None), Some(0));
        assert_eq!(
            choose_screen(&SCREENS, None, Some(9)),
            Some(0),
            "stale fallback index"
        );
        assert_eq!(choose_screen(&[], Some(point(0.0, 0.0)), None), None);
    }

    #[test]
    fn the_first_time_the_window_is_seventy_percent_wide_and_centred() {
        let (size, frame) = place(PRIMARY.visible, None, CHROME);
        assert!((size.width - 1728.0 * 0.70).abs() < 1e-9);
        assert!((frame.width - size.width).abs() < 1e-9);
        assert!((frame.height - (size.height + CHROME)).abs() < 1e-9);
        let centre_x = frame.x + frame.width / 2.0;
        let centre_y = frame.y + frame.height / 2.0;
        assert!((centre_x - 864.0).abs() < 1e-9);
        assert!((centre_y - (70.0 + 1014.0 / 2.0)).abs() < 1e-9);
    }

    #[test]
    fn a_display_with_negative_coordinates_gets_the_window_centred_on_it() {
        let stored = WindowSize {
            width: 1000.0,
            height: 600.0,
        };
        let (size, frame) = place(LEFT.visible, Some(stored), CHROME);
        assert_eq!(size, stored);
        assert!((frame.x - (-2560.0 + (2560.0 - 1000.0) / 2.0)).abs() < 1e-9);
        assert!((frame.y - (-200.0 + (1415.0 - 628.0) / 2.0)).abs() < 1e-9);
        assert!(LEFT.visible.contains(point(frame.x, frame.y)));
    }

    #[test]
    fn a_stored_size_larger_than_the_display_is_shrunk_to_fit_with_the_title_bar() {
        let small = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        };
        let (size, frame) = place(
            small,
            Some(WindowSize {
                width: 3000.0,
                height: 2000.0,
            }),
            CHROME,
        );
        assert!((frame.width - 1280.0).abs() < 1e-9);
        assert!((frame.height - 720.0).abs() < 1e-9);
        assert!((size.height - (720.0 - CHROME)).abs() < 1e-9);
        assert_eq!((frame.x, frame.y), (0.0, 0.0));
    }
}
