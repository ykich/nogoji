//! The window in front, handing focus back to it, and whether nogoji may
//! drive it.
//!
//! A target is a top-level window (`GA_ROOT` of the foreground window),
//! not a process: keys go to the foreground window, so the checks that the
//! target is still in front compare windows. Its process id tells nogoji's
//! own windows apart and makes a reused window handle count as another
//! target. Only the program's file name reaches the log, never the window
//! title (it often holds the user's text, such as a document name).

use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
use std::thread::sleep;
use std::time::{Duration, Instant};

use tauri::AppHandle;
use windows::core::PWSTR;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
    SetForegroundWindow, ShowWindow, GA_ROOT, SW_RESTORE,
};

use super::focus::focused_element;
use super::CallError;
use crate::platform::Refocused;

const UNKNOWN_PROGRAM: &str = "<unknown>";
/// Pause between foreground checks while waiting for a focus change.
const FOREGROUND_POLL: Duration = Duration::from_millis(10);
/// Longest [`return_focus`] waits for the target to be in front again.
pub const REFOCUS_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Longest program path `QueryFullProcessImageNameW` is given room for
/// (the `\\?\` limit).
const PROGRAM_PATH_LEN: usize = 32_768;
/// A `TOKEN_MANDATORY_LABEL` and its SID fit in this many bytes.
const LABEL_BUFFER_LEN: usize = 64;
/// Window classes of consoles: the classic console host and Windows
/// Terminal. There Ctrl+C without a selection stops the running program,
/// and a pasted line break runs a command.
const CONSOLE_CLASSES: [&str; 2] = ["ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS"];
/// Longest window class name (`GetClassNameW`).
const CLASS_NAME_LEN: usize = 256;

/// The window the text comes from and goes back to.
#[derive(Debug, Clone)]
pub struct Target {
    /// Top-level window (`GA_ROOT`), as an integer so the value stays
    /// `Send + Sync`.
    hwnd: isize,
    pub(super) pid: u32,
    /// The program's file name (`notepad.exe`), for the log; quoted when it
    /// holds anything but letters, digits, `.`, `_` and `-` (see
    /// [`loggable_program`]).
    program: String,
}

impl Target {
    /// True when `other` is the same window of the same process.
    pub fn same_as(&self, other: &Target) -> bool {
        self.hwnd == other.hwnd && self.pid == other.pid
    }

    /// True when the window is one of nogoji's own.
    pub fn is_self(&self) -> bool {
        self.pid == std::process::id()
    }

    /// Short name for the log: the program's file name (`<unknown>` when
    /// it cannot be read).
    pub fn log_name(&self) -> &str {
        &self.program
    }

    /// Full name for the log: `<program> pid=<pid>`.
    pub fn log_label(&self) -> String {
        format!("{} pid={}", self.program, self.pid)
    }

    fn window(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }
}

#[derive(Debug)]
pub enum RefocusError {
    NotRunning,
    FocusTimeout { activate_accepted: bool },
}

impl std::fmt::Display for RefocusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => write!(f, "original window is gone"),
            Self::FocusTimeout { activate_accepted } => write!(
                f,
                "original window did not come to the front in time (activate_accepted={activate_accepted})"
            ),
        }
    }
}

/// Whether nogoji may send keys to other apps at all. Windows asks no
/// permission for `SendInput`; what it blocks (a window running as
/// administrator) is checked per target by [`can_drive`].
pub fn input_permitted() -> bool {
    true
}

/// Why one target cannot be driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {
    /// It runs at a higher integrity level (as administrator): Windows
    /// drops the keys nogoji sends it, without an error.
    Elevated,
    /// Its integrity level could not be read, so it may be elevated.
    LevelUnknown,
    /// The focused element is a password field.
    PasswordField,
    /// A console (Command Prompt, PowerShell, Windows Terminal).
    Console,
}

impl TargetRefusal {
    /// The message for the window.
    pub fn message(self) -> &'static str {
        match self {
            Self::Elevated => {
                "このアプリは管理者として動いているため、nogoji からは修正できません。"
            }
            Self::LevelUnknown => {
                "このアプリが管理者として動いているかどうか確かめられなかったため、修正しませんでした。"
            }
            Self::PasswordField => "パスワードなどを入力する欄では修正しません。",
            Self::Console => {
                "コマンドプロンプトやターミナルでは修正しません（Ctrl+C で実行中の処理が止まることがあるため）。"
            }
        }
    }
}

/// Whether `target` can be driven, checked before the clipboard is touched
/// or a key is sent: not a console, not a window above nogoji's integrity
/// level, and no password field in focus (Ctrl+C is never sent to one).
pub fn can_drive(target: &Target) -> Result<(), TargetRefusal> {
    if is_console(&class_name(target.window())) {
        return Err(TargetRefusal::Console);
    }
    let theirs = integrity_level(target.pid).ok_or(TargetRefusal::LevelUnknown)?;
    let ours = integrity_level(std::process::id()).ok_or(TargetRefusal::LevelUnknown)?;
    if theirs > ours {
        return Err(TargetRefusal::Elevated);
    }
    if focused_element(target).secure_input {
        return Err(TargetRefusal::PasswordField);
    }
    Ok(())
}

/// The top-level window in front and its process, or `None` when nothing
/// is in front (the desktop switching, a lock screen).
fn foreground() -> Option<(HWND, u32)> {
    // SAFETY: plain queries; a null window gives a null ancestor.
    let hwnd = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
    if hwnd.is_invalid() {
        return None;
    }
    let pid = window_pid(hwnd);
    (pid != 0).then_some((hwnd, pid))
}

/// The window in front. Plain Win32 queries, answered on any thread, so
/// this never fails on Windows.
pub fn frontmost(_app: &AppHandle) -> Result<Option<Target>, CallError> {
    Ok(foreground().map(|(hwnd, pid)| Target {
        hwnd: hwnd.0 as isize,
        pid,
        program: program_name(pid).map_or_else(
            || UNKNOWN_PROGRAM.to_owned(),
            |name| loggable_program(&name),
        ),
    }))
}

/// A program name a log line can show as is: letters, digits, `.`, `_`
/// and `-` only; anything else (a space, `=`, a line break) is quoted.
fn loggable_program(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if plain {
        name.to_owned()
    } else {
        format!("{name:?}")
    }
}

/// The window's class name (empty when it cannot be read).
fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; CLASS_NAME_LEN];
    // SAFETY: the buffer is writable for its length; a stale handle gives 0.
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0)])
}

fn is_console(class: &str) -> bool {
    CONSOLE_CLASSES.contains(&class)
}

/// The process that owns `hwnd` (0 for no window).
fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out-pointer; a stale handle leaves it 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    pid
}

/// Brings `target` to the front again and waits (up to
/// [`REFOCUS_TIMEOUT`]) until it is. The caller hides nogoji's window
/// first; Windows then often activates the target by itself.
pub fn return_focus(_app: &AppHandle, target: &Target) -> Result<Refocused, RefocusError> {
    let started = Instant::now();
    let hwnd = target.window();
    // SAFETY: IsWindow accepts any value, including a stale handle. A
    // handle now used by another process's window is not the target.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || window_pid(hwnd) != target.pid {
        return Err(RefocusError::NotRunning);
    }
    // SAFETY: the handle names the target's window (checked above); each
    // call only fails or returns false.
    let activate_accepted = unsafe {
        if IsIconic(hwnd).as_bool() {
            let _was_visible = ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd).as_bool()
    };
    loop {
        if foreground().is_some_and(|(front, pid)| front == hwnd && pid == target.pid) {
            return Ok(Refocused {
                waited: started.elapsed(),
                activate_accepted,
            });
        }
        if started.elapsed() >= REFOCUS_TIMEOUT {
            return Err(RefocusError::FocusTimeout { activate_accepted });
        }
        sleep(FOREGROUND_POLL);
    }
}

/// A process handle with only `PROCESS_QUERY_LIMITED_INFORMATION`, which
/// Windows grants even for an elevated process of the same user.
fn open_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: a plain open; the handle is owned (and closed) from here on.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: `handle` is a fresh, open handle that nothing else owns.
    Some(unsafe { OwnedHandle::from_raw_handle(handle.0 as RawHandle) })
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    use std::os::windows::io::AsRawHandle;
    HANDLE(handle.as_raw_handle())
}

/// The file name of the program `pid` runs (`notepad.exe`).
fn program_name(pid: u32) -> Option<String> {
    let process = open_process(pid)?;
    let mut buffer = vec![0u16; PROGRAM_PATH_LEN];
    let mut len = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the buffer is writable for `len` units; `len` is updated to
    // the units written.
    unsafe {
        QueryFullProcessImageNameW(
            raw(&process),
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut len,
        )
    }
    .ok()?;
    let path = String::from_utf16_lossy(buffer.get(..len as usize)?);
    path.rsplit('\\').next().map(str::to_owned)
}

/// The integrity level of `pid` (the last sub-authority of its token's
/// mandatory label: 0x2000 medium, 0x3000 high, ...).
fn integrity_level(pid: u32) -> Option<u32> {
    let process = open_process(pid)?;
    let mut token = HANDLE::default();
    // SAFETY: `token` is a valid out-pointer; on success it is owned below.
    unsafe { OpenProcessToken(raw(&process), TOKEN_QUERY, &raw mut token) }.ok()?;
    // SAFETY: a fresh, open handle that nothing else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0 as RawHandle) };
    // u64s: aligned for TOKEN_MANDATORY_LABEL.
    let mut buffer = [0u64; LABEL_BUFFER_LEN / 8];
    let mut len = 0u32;
    // SAFETY: the buffer is writable for its size in bytes.
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            LABEL_BUFFER_LEN as u32,
            &raw mut len,
        )
    }
    .ok()?;
    // SAFETY: on success the buffer starts with a TOKEN_MANDATORY_LABEL
    // whose SID points into the same buffer, which is still alive.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        let last = u32::from(count.checked_sub(1)?);
        Some(*GetSidSubAuthority(sid, last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(hwnd: isize, pid: u32, program: &str) -> Target {
        Target {
            hwnd,
            pid,
            program: program.to_owned(),
        }
    }

    #[test]
    fn targets_are_the_same_when_window_and_process_match() {
        let a = target(0x1000, 42, "notepad.exe");
        assert!(a.same_as(&target(0x1000, 42, UNKNOWN_PROGRAM)));
        assert!(!a.same_as(&target(0x2000, 42, "notepad.exe")));
        // A window handle reused by another process.
        assert!(!a.same_as(&target(0x1000, 43, "notepad.exe")));
    }

    #[test]
    fn the_log_names_show_the_program_and_pid_only() {
        let a = target(0x1000, 42, "notepad.exe");
        assert_eq!(a.log_name(), "notepad.exe");
        assert_eq!(a.log_label(), "notepad.exe pid=42");
    }

    #[test]
    fn a_program_name_cannot_forge_a_log_field() {
        assert_eq!(loggable_program("notepad.exe"), "notepad.exe");
        assert_eq!(loggable_program("my_app-2.exe"), "my_app-2.exe");
        assert_eq!(loggable_program("a pid=1.exe"), "\"a pid=1.exe\"");
        assert_eq!(loggable_program("x\ny.exe"), "\"x\\ny.exe\"");
        assert_eq!(loggable_program("メモ.exe"), "\"メモ.exe\"");
        assert_eq!(loggable_program(""), "\"\"");
    }

    #[test]
    fn consoles_are_told_by_their_window_class() {
        assert!(is_console("ConsoleWindowClass"));
        assert!(is_console("CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(!is_console("Notepad"));
        assert!(!is_console("Chrome_WidgetWin_1"));
    }

    #[test]
    fn nogoji_itself_is_self() {
        assert!(target(0x1000, std::process::id(), "nogoji.exe").is_self());
        assert!(!target(0x1000, std::process::id() + 1, "x.exe").is_self());
    }

    #[test]
    fn this_process_has_a_readable_integrity_level_and_name() {
        let level = integrity_level(std::process::id()).expect("own level");
        // Medium (0x2000) or higher when run elevated.
        assert!(level >= 0x2000, "{level:#x}");
        let name = program_name(std::process::id()).expect("own name");
        assert!(
            std::path::Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
            "{name}"
        );
    }
}
