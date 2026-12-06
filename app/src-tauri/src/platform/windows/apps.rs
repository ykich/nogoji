//! The window in front and handing focus back to it. Whether nogoji may
//! drive it is decided in `drive`.
//!
//! A target is a top-level window (`GA_ROOT` of the foreground window),
//! not a process: keys go to the foreground window, so the checks that the
//! target is still in front compare windows. Its process id tells nogoji's
//! own windows apart and makes a reused window handle count as another
//! target. Only the program's file name reaches the log, never the window
//! title (it often holds the user's text, such as a document name).
//!
//! A UWP app's top-level window belongs to ApplicationFrameHost.exe; the
//! app itself runs in the process of its `Windows.UI.Core.CoreWindow`
//! child. That process is the target's "content" process: its name is
//! logged and checked, and its integrity level counts too.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use tauri::AppHandle;
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    IsIconic, IsWindow, SetForegroundWindow, ShowWindow, GA_ROOT, SW_RESTORE,
};

use super::CallError;
use crate::platform::Refocused;

const UNKNOWN_PROGRAM: &str = "<unknown>";
/// Pause between foreground checks while waiting for a focus change.
const FOREGROUND_POLL: Duration = Duration::from_millis(10);
/// Longest [`return_focus`] waits for the target to be in front again.
pub const REFOCUS_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Longest program path `QueryFullProcessImageNameW` is given room for.
const PROGRAM_PATH_LEN: usize = 32_768;
/// Longest window class name (`GetClassNameW`).
const CLASS_NAME_LEN: usize = 256;
/// The frame window of a UWP app, and the child its app draws in.
const UWP_FRAME_CLASS: &str = "ApplicationFrameWindow";

/// The window the text comes from and goes back to.
#[derive(Debug, Clone)]
pub struct Target {
    /// Top-level window (`GA_ROOT`), as an integer so the value stays
    /// `Send + Sync`.
    hwnd: isize,
    pid: u32,
    /// The process that draws the window's content: `pid`, or for a UWP
    /// frame the process of its CoreWindow.
    pub(super) content_pid: u32,
    /// The content process's file name, lowercased, for the checks in
    /// `drive`; `None` when it cannot be read.
    pub(super) program_key: Option<String>,
    /// The same name for the log; quoted when it holds anything but
    /// letters, digits, `.`, `_` and `-` (see [`loggable_program`]).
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
        if self.content_pid == self.pid {
            format!("{} pid={}", self.program, self.pid)
        } else {
            format!(
                "{} pid={} content_pid={}",
                self.program, self.pid, self.content_pid
            )
        }
    }

    pub(super) fn window(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// The processes whose integrity level counts: the window's, and the
    /// content process when it is another one.
    pub(super) fn processes(&self) -> Vec<u32> {
        if self.content_pid == self.pid {
            vec![self.pid]
        } else {
            vec![self.pid, self.content_pid]
        }
    }

    /// True when `pid` is the window's process or its content process.
    pub(super) fn owns_process(&self, pid: u32) -> bool {
        pid == self.pid || pid == self.content_pid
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
/// administrator) is checked per target by `can_drive`.
pub fn input_permitted() -> bool {
    true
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

/// The last window in front that was not nogoji's own, as [`frontmost`]
/// last saw it. Usually the flow's target (taken at the hotkey), but every
/// later call updates it too: if the user switched to another program
/// before a check, it is that program's window. `place_window` takes the
/// caret only from it, so this decides placement, never where keys go.
static LAST_TARGET: AtomicIsize = AtomicIsize::new(0);

/// The window [`frontmost`] last reported that is not nogoji's own; null
/// before any.
pub(super) fn last_target_window() -> HWND {
    HWND(LAST_TARGET.load(Ordering::Relaxed) as *mut c_void)
}

/// The window in front. Plain Win32 queries, answered on any thread, so
/// this never fails on Windows.
pub fn frontmost(_app: &AppHandle) -> Result<Option<Target>, CallError> {
    let front = foreground();
    if let Some((hwnd, pid)) = front {
        if pid != std::process::id() {
            LAST_TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
        }
    }
    Ok(front.map(|(hwnd, pid)| {
        let content = content_process(hwnd, pid);
        // A UWP frame whose app cannot be found has no name: `can_drive`
        // then refuses it.
        let name = content.and_then(program_name);
        let content_pid = content.unwrap_or(pid);
        Target {
            hwnd: hwnd.0 as isize,
            pid,
            content_pid,
            program_key: name.as_deref().map(str::to_lowercase),
            program: name.map_or_else(
                || UNKNOWN_PROGRAM.to_owned(),
                |name| loggable_program(&name),
            ),
        }
    }))
}

/// The process that draws `hwnd`'s content: `pid` itself, or for a UWP
/// frame the process of its CoreWindow child (the first one: a frame hosts
/// one app). `None` for a frame whose CoreWindow cannot be found (a
/// suspended app, another hosting layout), or a window whose class cannot
/// be read.
fn content_process(hwnd: HWND, pid: u32) -> Option<u32> {
    if class_name(hwnd)? == UWP_FRAME_CLASS {
        uwp_core_pid(hwnd)
    } else {
        Some(pid)
    }
}

fn uwp_core_pid(frame: HWND) -> Option<u32> {
    // SAFETY: a plain search among the frame's children.
    let core =
        unsafe { FindWindowExW(Some(frame), None, w!("Windows.UI.Core.CoreWindow"), None) }.ok()?;
    let pid = window_pid(core);
    (pid != 0).then_some(pid)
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

/// The window's class name, or `None` when it cannot be read (a window
/// that is gone).
pub(super) fn class_name(hwnd: HWND) -> Option<String> {
    let mut buffer = [0u16; CLASS_NAME_LEN];
    // SAFETY: the buffer is writable for its length; a stale handle gives 0.
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    let len = usize::try_from(len).ok().filter(|len| *len > 0)?;
    Some(String::from_utf16_lossy(buffer.get(..len)?))
}

/// Whose process wrote the clipboard, as the log names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Writer {
    /// nogoji itself.
    Nogoji,
    /// The process drawing the target's content (for a UWP app its own
    /// process, not the frame host all UWP apps share).
    SameProcess,
    /// Any other process (a helper, a clipboard tool, another program).
    OtherProcess,
}

impl Writer {
    fn label(self) -> &'static str {
        match self {
            Self::Nogoji => "nogoji",
            Self::SameProcess => "same-process",
            Self::OtherProcess => "other-process",
        }
    }
}

fn writer_kind(owner_pid: u32, own_pid: u32, target_pids: &[u32]) -> Writer {
    if owner_pid == own_pid {
        Writer::Nogoji
    } else if target_pids.contains(&owner_pid) {
        Writer::SameProcess
    } else {
        Writer::OtherProcess
    }
}

/// For the log after nogoji's copy, with the clipboard closed again: whose
/// process `owner_pid` (the clipboard owner window's) is, that program's
/// file name, and the target's (file names only, never a path or text).
/// The target is [`last_target_window`]: the hotkey's target, unless the
/// user switched programs before the copy; `target=<unknown>` when its
/// content process cannot be found (a window that is gone, a suspended
/// UWP app). Every `frontmost` call runs on the flow's thread, so while
/// the copy is awaited the last one is the flow's own check that the
/// target is still in front (any other app there has ended the flow).
///
/// Returns the kind too, for the refusal: see [`refusable_writer`].
pub(super) fn clipboard_writer(owner_pid: u32) -> (Option<Writer>, String) {
    let target = last_target_window();
    let window = window_pid(target);
    let content = content_process(target, window).filter(|pid| *pid != 0);
    // Like `Target::owns_process`: the window's process or its content's.
    let target_pids: Vec<u32> = content
        .map(|content| vec![window, content])
        .unwrap_or_default();
    let kind = writer_kind(owner_pid, std::process::id(), &target_pids);
    let line = format!(
        "owner={} program={} target={}",
        kind.label(),
        loggable_name(owner_pid),
        content.map_or_else(|| UNKNOWN_PROGRAM.to_owned(), loggable_name)
    );
    (refusable_writer(kind, content.is_some()), line)
}

/// The writer the refusal goes by: `None` without a known target, where
/// every owner reads as another process, which tells nothing about who
/// wrote it (the log still shows `other-process target=<unknown>`).
fn refusable_writer(kind: Writer, target_known: bool) -> Option<Writer> {
    target_known.then_some(kind)
}

/// The process's file name as the log shows it.
fn loggable_name(pid: u32) -> String {
    program_name(pid).map_or_else(
        || UNKNOWN_PROGRAM.to_owned(),
        |name| loggable_program(&name),
    )
}

/// The process that owns `hwnd` (0 for no window).
pub(super) fn window_pid(hwnd: HWND) -> u32 {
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
pub(super) fn open_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: a plain open; the handle is owned (and closed) from here on.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: `handle` is a fresh, open handle that nothing else owns.
    Some(unsafe { OwnedHandle::from_raw_handle(handle.0 as RawHandle) })
}

pub(super) fn raw(handle: &OwnedHandle) -> HANDLE {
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

#[cfg(test)]
pub(super) fn target_for_test(pid: u32, content_pid: u32, program: Option<&str>) -> Target {
    Target {
        hwnd: 0x1000,
        pid,
        content_pid,
        program_key: program.map(str::to_lowercase),
        program: program.unwrap_or(UNKNOWN_PROGRAM).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_writer_is_named_by_whose_process_it_is() {
        let (own, target, content) = (10, 20, 21);
        let targets = [target, content];
        assert_eq!(writer_kind(own, own, &targets), Writer::Nogoji);
        assert_eq!(writer_kind(target, own, &targets), Writer::SameProcess);
        assert_eq!(writer_kind(content, own, &targets), Writer::SameProcess);
        assert_eq!(writer_kind(30, own, &targets), Writer::OtherProcess);
        // No target known: anyone else is another process.
        assert_eq!(writer_kind(target, own, &[]), Writer::OtherProcess);
        assert_eq!(Writer::SameProcess.label(), "same-process");
    }

    /// Without a known target every writer looks like another process, so
    /// none is handed on to refuse the copy.
    #[test]
    fn a_writer_counts_for_the_refusal_only_against_a_known_target() {
        assert_eq!(
            refusable_writer(Writer::OtherProcess, true),
            Some(Writer::OtherProcess)
        );
        assert_eq!(
            refusable_writer(Writer::SameProcess, true),
            Some(Writer::SameProcess)
        );
        assert_eq!(refusable_writer(Writer::OtherProcess, false), None);
    }

    fn target(hwnd: isize, pid: u32, program: &str) -> Target {
        Target {
            hwnd,
            ..target_for_test(pid, pid, Some(program))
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
    fn a_uwp_target_owns_its_frame_and_content_processes() {
        let frame = target_for_test(10, 20, Some("Calculator.exe"));
        assert!(frame.owns_process(10) && frame.owns_process(20));
        assert!(!frame.owns_process(30));
        assert_eq!(frame.processes(), [10, 20]);
        assert_eq!(target_for_test(10, 10, None).processes(), [10]);
        assert_eq!(frame.program_key.as_deref(), Some("calculator.exe"));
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
    fn nogoji_itself_is_self() {
        assert!(target(0x1000, std::process::id(), "nogoji.exe").is_self());
        assert!(!target(0x1000, std::process::id() + 1, "x.exe").is_self());
    }

    #[test]
    fn this_process_has_a_readable_name() {
        let name = program_name(std::process::id()).expect("own name");
        assert!(
            std::path::Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
            "{name}"
        );
    }

    #[test]
    fn a_window_whose_class_cannot_be_read_has_no_known_content() {
        assert_eq!(class_name(HWND::default()), None);
        assert_eq!(content_process(HWND::default(), 42), None);
    }

    #[test]
    fn a_uwp_frame_shows_its_content_process_in_the_log() {
        let frame = target_for_test(10, 20, Some("Calculator.exe"));
        assert_eq!(frame.log_label(), "Calculator.exe pid=10 content_pid=20");
    }
}
