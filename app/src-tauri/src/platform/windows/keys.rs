//! Synthetic Ctrl+C / Ctrl+V / Ctrl+A / → with `SendInput`, and waiting
//! for physically held keys to be released. Runs on the flow's thread.
//!
//! Unlike macOS, the keys are virtual keys, so Ctrl+C means the letter C
//! of the current layout. Each shortcut goes in one `SendInput` call, so
//! no physical key press can land between its events. Windows drops keys
//! sent to a window of a higher integrity level without an error; that is
//! refused before by `can_drive`.

use std::mem::size_of;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY,
    VK_CONTROL, VK_RIGHT,
};

use crate::platform::Shortcut;

const VK_A: VIRTUAL_KEY = VIRTUAL_KEY(0x41);
const VK_C: VIRTUAL_KEY = VIRTUAL_KEY(0x43);
const VK_V: VIRTUAL_KEY = VIRTUAL_KEY(0x56);

const KEY_RELEASE_POLL: Duration = Duration::from_millis(10);
/// Longest [`wait_keys_released`] waits.
pub const KEY_RELEASE_TIMEOUT: Duration = Duration::from_millis(2_000);

/// The keyboard's virtual keys (below 8 are mouse buttons; 0xFF is
/// reserved).
const FIRST_KEY: i32 = 0x08;
const LAST_KEY: i32 = 0xFE;

#[derive(Debug)]
pub enum KeyError {
    ReleaseTimeout,
    /// `SendInput` took fewer events than given (another program blocks
    /// input).
    NotSent {
        sent: u32,
        given: u32,
        os_error: i32,
    },
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReleaseTimeout => write!(f, "keys were not released before the timeout"),
            Self::NotSent {
                sent,
                given,
                os_error,
            } => write!(
                f,
                "SendInput took {sent} of {given} key events (os error {os_error})"
            ),
        }
    }
}

/// Keys that can read as held all the time: the lock keys and the IME
/// mode keys of Japanese, Korean and Chinese keyboards.
fn is_toggle_like(key: i32) -> bool {
    // Caps Lock, Num Lock, Scroll Lock.
    matches!(key, 0x14 | 0x90 | 0x91)
        // Kana/Hangul, IME on, Junja, Final, Hanja/Kanji, IME off.
        || (0x15..=0x1A).contains(&key)
        // OEM keys of Japanese keyboards (英数, カタカナ, 半角/全角, ...).
        || (0xF0..=0xF6).contains(&key)
}

fn any_key_held() -> bool {
    (FIRST_KEY..=LAST_KEY)
        .filter(|key| !is_toggle_like(*key))
        // SAFETY: a plain query; the high bit says the key is down now.
        .any(|key| unsafe { GetAsyncKeyState(key) } < 0)
}

/// Blocks until no key is physically held, so the synthetic Ctrl+C is not
/// merged with the hotkey's modifiers, and a still held hotkey letter
/// cannot auto-repeat into the target window.
pub fn wait_keys_released(timeout: Duration) -> Result<Duration, KeyError> {
    let started = Instant::now();
    loop {
        if !any_key_held() {
            return Ok(started.elapsed());
        }
        if started.elapsed() >= timeout {
            return Err(KeyError::ReleaseTimeout);
        }
        sleep(KEY_RELEASE_POLL);
    }
}

/// Sends `shortcut` to the window in front: Ctrl+C / Ctrl+V / Ctrl+A, or
/// a plain → for [`Shortcut::Collapse`].
pub fn send(shortcut: Shortcut) -> Result<(), KeyError> {
    let inputs = match shortcut {
        Shortcut::Copy => with_ctrl(VK_C),
        Shortcut::Paste => with_ctrl(VK_V),
        Shortcut::SelectAll => with_ctrl(VK_A),
        // The → of the arrow-key block, not the numeric keypad's 6.
        Shortcut::Collapse => vec![
            key(VK_RIGHT, KEYEVENTF_EXTENDEDKEY),
            key(VK_RIGHT, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
        ],
    };
    send_inputs(&inputs)
}

/// Ctrl down, `letter` down and up, Ctrl up.
fn with_ctrl(letter: VIRTUAL_KEY) -> Vec<INPUT> {
    let down = KEYBD_EVENT_FLAGS(0);
    vec![
        key(VK_CONTROL, down),
        key(letter, down),
        key(letter, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ]
}

/// One key event, with the key's scan code too: some programs (games,
/// remote tools, some editors) read the scan code rather than the virtual
/// key.
fn key(virtual_key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    // SAFETY: a plain lookup in the current layout; 0 when there is none.
    let scan = unsafe { MapVirtualKeyW(u32::from(virtual_key.0), MAPVK_VK_TO_VSC) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: virtual_key,
                wScan: u16::try_from(scan).unwrap_or(0),
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs(inputs: &[INPUT]) -> Result<(), KeyError> {
    let given = inputs.len() as u32;
    // SAFETY: the slice holds complete keyboard INPUTs of the given size.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent == given {
        Ok(())
    } else {
        Err(KeyError::NotSent {
            sent,
            given,
            os_error: std::io::Error::last_os_error().raw_os_error().unwrap_or(0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_event_carries_its_scan_code() {
        for virtual_key in [VK_A, VK_C, VK_V, VK_CONTROL, VK_RIGHT] {
            let input = key(virtual_key, KEYBD_EVENT_FLAGS(0));
            // SAFETY: `key` builds a keyboard INPUT.
            let scan = unsafe { input.Anonymous.ki.wScan };
            assert_ne!(scan, 0, "{virtual_key:?}");
        }
    }

    fn keys_of(inputs: &[INPUT]) -> Vec<(u16, u32)> {
        inputs
            .iter()
            // SAFETY: every INPUT built here is a keyboard one.
            .map(|input| unsafe { (input.Anonymous.ki.wVk.0, input.Anonymous.ki.dwFlags.0) })
            .collect()
    }

    #[test]
    fn a_ctrl_shortcut_presses_ctrl_around_the_letter() {
        let up = KEYEVENTF_KEYUP.0;
        assert_eq!(
            keys_of(&with_ctrl(VK_C)),
            [(0x11, 0), (0x43, 0), (0x43, up), (0x11, up)]
        );
    }

    #[test]
    fn lock_and_ime_keys_are_not_waited_for() {
        for key in [0x14, 0x90, 0x91, 0x15, 0x19, 0xF3, 0xF4] {
            assert!(is_toggle_like(key), "{key:#x}");
        }
        for key in [0x10, 0x11, 0x12, 0x43, 0x1C, 0x1D, 0x7B] {
            assert!(!is_toggle_like(key), "{key:#x}");
        }
    }
}
