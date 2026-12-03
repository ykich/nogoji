//! Synthetic Cmd+C / Cmd+V via CGEvent, and waiting for physical key release.
//! Requires the Accessibility permission; without it posting silently no-ops.
//!
//! Runs on the flow's background thread (see the table in [`super`]).

use std::thread::sleep;
use std::time::{Duration, Instant};

use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGKeyCode,
};

use crate::platform::Shortcut;

/// Virtual keycodes are physical key positions (ANSI "C" and "V" positions).
/// On non-QWERTY layouts (e.g. Dvorak) these positions produce other letters.
/// Cmd+A (select all), for the select-all option.
const KEYCODE_A: CGKeyCode = 0;
const KEYCODE_C: CGKeyCode = 8;
const KEYCODE_V: CGKeyCode = 9;
/// → (moves the caret to the end of a selection, which undoes it).
const KEYCODE_RIGHT_ARROW: CGKeyCode = 124;

const KEY_RELEASE_POLL: Duration = Duration::from_millis(10);
pub const KEY_RELEASE_TIMEOUT: Duration = Duration::from_millis(2_000);
/// Gap between the synthetic key-down and key-up.
const KEY_DOWN_UP_GAP: Duration = Duration::from_millis(10);

const KEYCODE_SCAN_END: CGKeyCode = 128;
/// Keycodes 54..=63 are modifier keys (incl. Caps Lock, Fn); those are
/// covered by the flag check instead, because a latched Caps Lock would
/// otherwise read as "held".
const MODIFIER_KEYCODES: std::ops::RangeInclusive<CGKeyCode> = 54..=63;

#[derive(Debug)]
pub enum KeyError {
    ReleaseTimeout,
    EventSourceUnavailable,
    EventCreationFailed,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReleaseTimeout => write!(f, "keys were not released before the timeout"),
            Self::EventSourceUnavailable => write!(f, "CGEventSource could not be created"),
            Self::EventCreationFailed => write!(f, "CGEvent could not be created"),
        }
    }
}

fn held_modifiers() -> CGEventFlags {
    let mask = CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskCommand
        | CGEventFlags::MaskShift;
    CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState) & mask
}

fn any_plain_key_held() -> bool {
    (0..KEYCODE_SCAN_END)
        .filter(|keycode| !MODIFIER_KEYCODES.contains(keycode))
        .any(|keycode| CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, keycode))
}

/// Blocks until no modifier and no ordinary key is physically held, so the
/// synthetic Cmd+C is not merged with the hotkey's Ctrl+Option, and a still
/// held hotkey letter cannot auto-repeat into the target app.
pub fn wait_keys_released(timeout: Duration) -> Result<Duration, KeyError> {
    let started = Instant::now();
    loop {
        if held_modifiers().is_empty() && !any_plain_key_held() {
            return Ok(started.elapsed());
        }
        if started.elapsed() >= timeout {
            return Err(KeyError::ReleaseTimeout);
        }
        sleep(KEY_RELEASE_POLL);
    }
}

/// Sends `shortcut` to the frontmost app: Cmd+C / Cmd+V / Cmd+A, or a plain
/// → for [`Shortcut::Collapse`].
pub fn send(shortcut: Shortcut) -> Result<(), KeyError> {
    match shortcut {
        Shortcut::Copy => post_cmd_key(KEYCODE_C),
        Shortcut::Paste => post_cmd_key(KEYCODE_V),
        Shortcut::SelectAll => post_cmd_key(KEYCODE_A),
        Shortcut::Collapse => post_plain_key(KEYCODE_RIGHT_ARROW),
    }
}

/// Posts Cmd+<keycode> (key-down then key-up) with the flags set to Command only.
fn post_cmd_key(keycode: CGKeyCode) -> Result<(), KeyError> {
    post_key(keycode, CGEventFlags::MaskCommand)
}

/// Posts <keycode> with no modifier (key-down then key-up).
fn post_plain_key(keycode: CGKeyCode) -> Result<(), KeyError> {
    post_key(keycode, CGEventFlags::empty())
}

fn post_key(keycode: CGKeyCode, flags: CGEventFlags) -> Result<(), KeyError> {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .ok_or(KeyError::EventSourceUnavailable)?;
    for key_down in [true, false] {
        let event = CGEvent::new_keyboard_event(Some(&source), keycode, key_down)
            .ok_or(KeyError::EventCreationFailed)?;
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        if key_down {
            sleep(KEY_DOWN_UP_GAP);
        }
    }
    Ok(())
}
