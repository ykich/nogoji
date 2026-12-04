//! Windows: **compile-only stub**. It has the same names and signatures as
//! the macOS module (the names the common code may use are the one list in
//! `seam_names!` in `platform/mod.rs`; nothing else leaves `platform`), so
//! `cargo check` on Windows can show that the common code builds without
//! macOS-only code. Nothing here works yet: every
//! function panics with `unimplemented!`, and the constants are placeholders.
//! It adds no dependency (a window handle is kept as `isize`, not as the
//! `windows` crate's `HWND`, so `Target` stays `Send + Sync`).
//!
//! # Open questions for the Windows implementation
//!
//! - **File identity** (`fs::opened_identity`, `fs::path_identity`): stable
//!   std's `Metadata` has no file index, volume serial number or change
//!   time on Windows (`windows_by_handle` is unstable). They need a handle:
//!   `GetFileInformationByHandleEx` with `FileIdInfo` (volume `u64` + file
//!   id `u128`) and `FILE_BASIC_INFO.ChangeTime` (the ctime equivalent, in
//!   100 ns units; keep them all). `opened_identity` already gets the open
//!   `File`; `path_identity` has to open the path itself
//!   (`FILE_FLAG_BACKUP_SEMANTICS`, and `FILE_FLAG_OPEN_REPARSE_POINT` for
//!   `LinkMode::NoFollow`). The macOS side makes no extra call for either.
//!   A file id of 0, or a volume that is not NTFS or ReFS (ids not
//!   stable), must count as "changed".
//! - **Reads** (`fs::apply_open_flags`, `fs::check_opened`): `no_block` and
//!   `no_ctty` are no-ops. `no_follow` is
//!   `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`, and then
//!   `check_opened` refuses the file if it has **any**
//!   `FILE_ATTRIBUTE_REPARSE_POINT` (junctions and mount points too, not
//!   only the symlink tag), with an error that `fs::is_symlink_refusal`
//!   recognises (macOS keeps its `ELOOP` check).
//!
//! # Security requirements for the Windows implementation
//!
//! - **Owner-only from creation.** `fs::create_private_file` and
//!   `fs::create_private_dir` create with a *protected* DACL (no inherited
//!   entries) that grants only the user, SYSTEM and Administrators
//!   (`CreateFileW` / `CreateDirectoryW` with `SECURITY_ATTRIBUTES`). Never
//!   rely on the ACL inherited from the parent folder. `AppendLog` and the
//!   symlink-refusing kinds also run the `check_opened` rule above, inside
//!   `create_private_file`.
//! - **Change a DACL through the handle**, never by path:
//!   `ReOpenFile(.., WRITE_DAC)` then `SetSecurityInfo` (not
//!   `SetNamedSecurityInfoW`). This is `fs::tighten_file` and
//!   `fs::restrict_dir`; `fs::Tightened` has its own Windows text (the macOS
//!   log line stays as it is).
//! - **Owner check.** Refuse a file or folder whose owner SID is not the
//!   user. `fs::folder_is_private` opens the folder once and reads owner and
//!   DACL from that handle (no stat-then-reopen), returning `Err` when the
//!   security information cannot be read.
//! - **The download `.part` file** is opened without `FILE_SHARE_DELETE`
//!   and renamed by its handle (`SetFileInformationByHandle`), so nobody can
//!   swap it between the checks and the rename.
//! - **A failed rename** of fsutil's `.tmp` file removes it (or retries);
//!   it must not be left behind holding a copy.
//! - **No `SeBackupPrivilege`**: `FILE_FLAG_BACKUP_SEMANTICS` is only for
//!   opening folders; never enable the privilege.
//! - **Tests**: add Windows tests (a junction, a symlink, an ACL that others
//!   can read, a reparse point at each refused path) to stand in for the
//!   about 30 `#[cfg(unix)]` file tests.
//! - **Check in std's source** before relying on it: whether `create_new`
//!   adds `FILE_FLAG_OPEN_REPARSE_POINT`; what `FileType::is_symlink` says
//!   for a junction; that `OpenOptions` and `DirBuilder` have no stable way
//!   to pass `SECURITY_ATTRIBUTES` (so creation goes through `CreateFileW` /
//!   `CreateDirectoryW` directly).
//!
//! # Other open questions
//!
//! - **Free space and durability**: `fs::free_space` is
//!   `GetDiskFreeSpaceExW`; `fs::sync_dir` may do nothing.
//! - **Clipboard**: `ClipboardCallError::is_busy` is true when
//!   `OpenClipboard` kept failing (another app holds it); the common flow
//!   then stops with "clipboard busy" instead of "main thread unavailable".
//! - **Hotkey**: the default must not be Ctrl+Alt (AltGr on some layouts);
//!   the one below is a placeholder.
//! - The design notes for the rest (`Target`, `can_drive`, `return_focus`,
//!   keys, the focused element, placing the window) are in the private
//!   repository's .grill/2026-12-03-windows-port-design.md.

// A stub: fields and arguments are not used until the real code is written.
#![allow(dead_code, unused_variables)]

use std::time::Duration;

use tauri::{AppHandle, WebviewWindow};

use crate::platform::{PlaceError, Refocused, Shortcut};
use crate::select_all::FocusInfo;
use crate::window_size::WindowSize;

/// Longest `return_focus` waits for the target to be in front again.
pub const REFOCUS_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Longest `wait_keys_released` waits.
pub const KEY_RELEASE_TIMEOUT: Duration = Duration::from_millis(2_000);

/// The window the text comes from and goes back to.
#[derive(Debug, Clone)]
pub struct Target {
    /// Top-level window (`GA_ROOT`), as an integer so the value stays
    /// `Send + Sync`.
    hwnd: isize,
    pid: u32,
}

impl Target {
    pub fn same_as(&self, other: &Target) -> bool {
        unimplemented!("windows: Target::same_as")
    }

    pub fn is_self(&self) -> bool {
        unimplemented!("windows: Target::is_self")
    }

    pub fn log_name(&self) -> &str {
        unimplemented!("windows: Target::log_name")
    }

    pub fn log_label(&self) -> String {
        unimplemented!("windows: Target::log_label")
    }
}

/// Why a target cannot be driven (none yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {}

impl TargetRefusal {
    pub fn message(self) -> &'static str {
        match self {}
    }
}

/// Declares an error type with no values yet (Display and Debug only).
macro_rules! no_error_yet {
    ($($name:ident),*) => {$(
        #[derive(Debug)]
        pub enum $name {}

        impl std::fmt::Display for $name {
            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match *self {}
            }
        }
    )*};
}

no_error_yet!(
    CallError,
    RefocusError,
    KeyError,
    ClipboardWriteError,
    ClipboardCallError
);

impl ClipboardCallError {
    /// True when another app holds the clipboard.
    pub fn is_busy(&self) -> bool {
        match *self {}
    }
}

/// The clipboard's formats, owned.
pub struct ClipboardSnapshot {
    change_count: crate::platform::ChangeCount,
}

impl ClipboardSnapshot {
    pub fn change_count(&self) -> crate::platform::ChangeCount {
        self.change_count
    }

    pub fn describe(&self) -> String {
        unimplemented!("windows: ClipboardSnapshot::describe")
    }
}

pub fn input_permitted() -> bool {
    unimplemented!("windows: input_permitted")
}

pub fn can_drive(target: &Target) -> Result<(), TargetRefusal> {
    unimplemented!("windows: can_drive")
}

pub fn frontmost(app: &AppHandle) -> Result<Option<Target>, CallError> {
    unimplemented!("windows: frontmost")
}

pub fn return_focus(app: &AppHandle, target: &Target) -> Result<Refocused, RefocusError> {
    unimplemented!("windows: return_focus")
}

pub fn send(shortcut: Shortcut) -> Result<(), KeyError> {
    unimplemented!("windows: send")
}

pub fn wait_keys_released(timeout: Duration) -> Result<Duration, KeyError> {
    unimplemented!("windows: wait_keys_released")
}

pub fn focused_element(target: &Target) -> FocusInfo {
    unimplemented!("windows: focused_element")
}

pub fn loggable_role(role: Option<&str>) -> String {
    unimplemented!("windows: loggable_role")
}

pub fn place_window(
    app: &AppHandle,
    window: &WebviewWindow,
    stored: Option<WindowSize>,
) -> Result<Option<usize>, PlaceError> {
    unimplemented!("windows: place_window")
}

pub mod clipboard {
    use tauri::AppHandle;

    use super::{ClipboardCallError, ClipboardSnapshot};
    use crate::platform::{ChangeCount, RestoreReport, TextRead, WriteFailed};

    pub fn change_count(app: &AppHandle) -> Result<ChangeCount, ClipboardCallError> {
        unimplemented!("windows: clipboard::change_count")
    }

    pub fn snapshot(app: &AppHandle) -> Result<ClipboardSnapshot, ClipboardCallError> {
        unimplemented!("windows: clipboard::snapshot")
    }

    pub fn read_text(app: &AppHandle) -> Result<TextRead, ClipboardCallError> {
        unimplemented!("windows: clipboard::read_text")
    }

    pub fn write_transient(
        app: &AppHandle,
        text: String,
    ) -> Result<Result<ChangeCount, WriteFailed>, ClipboardCallError> {
        unimplemented!("windows: clipboard::write_transient")
    }

    pub fn restore_if_unchanged(
        app: &AppHandle,
        snapshot: ClipboardSnapshot,
        expected: ChangeCount,
    ) -> Result<RestoreReport, ClipboardCallError> {
        unimplemented!("windows: clipboard::restore_if_unchanged")
    }
}

pub mod fs {
    use std::fs::{File, Metadata, OpenOptions};
    use std::path::Path;

    use crate::platform::{LinkMode, OpenFlags, PrivateFile};

    /// Volume serial number and file id (`FileIdInfo`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct FileKey {
        volume: u64,
        file_id: u128,
    }

    /// `FILE_BASIC_INFO.ChangeTime`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ChangeStamp {
        /// In 100 ns units, as Windows reports it: sub-second changes count.
        change_time: i64,
    }

    /// 100 ns units per second and nanoseconds per 100 ns unit.
    const TICKS_PER_SECOND: i64 = 10_000_000;
    const NANOS_PER_TICK: i64 = 100;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct FileIdentity {
        pub key: FileKey,
        pub changed: ChangeStamp,
    }

    impl FileIdentity {
        #[cfg(test)]
        pub fn for_test(device: u64, inode: u64, changed: (i64, i64)) -> Self {
            Self {
                key: FileKey {
                    volume: device,
                    file_id: u128::from(inode),
                },
                changed: ChangeStamp {
                    // Rounded up, so any sub-second part stays a change;
                    // saturating, so no test value can overflow.
                    change_time: changed.0.saturating_mul(TICKS_PER_SECOND).saturating_add(
                        changed.1.saturating_add(NANOS_PER_TICK - 1) / NANOS_PER_TICK,
                    ),
                },
            }
        }
    }

    pub fn opened_identity(file: &File, metadata: &Metadata) -> std::io::Result<FileIdentity> {
        unimplemented!("windows: fs::opened_identity")
    }

    pub fn path_identity(
        path: &Path,
        links: LinkMode,
    ) -> std::io::Result<(Metadata, FileIdentity)> {
        unimplemented!("windows: fs::path_identity")
    }

    pub fn folder_is_private(folder: &Path) -> std::io::Result<bool> {
        unimplemented!("windows: fs::folder_is_private")
    }

    pub fn free_space(path: &Path) -> std::io::Result<u64> {
        unimplemented!("windows: fs::free_space")
    }

    pub fn sync_dir(folder: &Path) -> std::io::Result<()> {
        unimplemented!("windows: fs::sync_dir")
    }

    pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
        unimplemented!("windows: fs::create_private_dir")
    }

    pub fn restrict_dir(path: &Path) -> std::io::Result<()> {
        unimplemented!("windows: fs::restrict_dir")
    }

    pub fn create_private_file(path: &Path, kind: PrivateFile) -> std::io::Result<File> {
        unimplemented!("windows: fs::create_private_file")
    }

    pub fn apply_open_flags(options: &mut OpenOptions, flags: OpenFlags) -> &mut OpenOptions {
        unimplemented!("windows: fs::apply_open_flags")
    }

    pub fn check_opened(file: &File, flags: OpenFlags) -> std::io::Result<()> {
        unimplemented!("windows: fs::check_opened")
    }

    pub fn is_symlink_refusal(error: &std::io::Error) -> bool {
        unimplemented!("windows: fs::is_symlink_refusal")
    }

    /// A file's access was narrowed to its owner (Windows: its DACL).
    pub struct Tightened;

    impl std::fmt::Display for Tightened {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            unimplemented!("windows: fs::Tightened")
        }
    }

    pub fn tighten_file(file: &File, metadata: &Metadata) -> std::io::Result<Option<Tightened>> {
        unimplemented!("windows: fs::tighten_file")
    }
}

pub mod shell {
    use std::path::Path;

    use crate::platform::{RevealAs, ShellError};

    pub fn reveal(path: &Path, how: RevealAs) -> Result<(), ShellError> {
        unimplemented!("windows: shell::reveal")
    }

    pub fn open_permission_settings() -> Result<(), ShellError> {
        unimplemented!("windows: shell::open_permission_settings")
    }
}

pub mod autostart {
    use std::path::Path;

    /// Why the login item is not registered for this executable (none yet).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LocationProblem {}

    impl LocationProblem {
        pub fn message(self) -> &'static str {
            match self {}
        }
    }

    pub fn location_check(exe: &Path, home: &Path) -> Result<(), LocationProblem> {
        unimplemented!("windows: autostart::location_check")
    }
}

pub mod hotkey {
    use tauri_plugin_global_shortcut::{Code, Modifiers};

    /// Placeholder (see the open questions above).
    pub const DEFAULT: &str = "Ctrl+Shift+X";

    /// Placeholder: written out, so a label reads `Ctrl+Alt+X`.
    pub const MODIFIER_SYMBOLS: [(Modifiers, &str); 4] = [
        (Modifiers::CONTROL, "Ctrl+"),
        (Modifiers::ALT, "Alt+"),
        (Modifiers::SHIFT, "Shift+"),
        (Modifiers::SUPER, "Win+"),
    ];

    pub const KEY_SYMBOLS: &[(Code, &str)] = &[];

    /// What nogoji itself sends to copy and paste (Ctrl+C, Ctrl+V).
    pub const RESERVED: &[(Modifiers, Code)] = &[
        (Modifiers::CONTROL, Code::KeyC),
        (Modifiers::CONTROL, Code::KeyV),
    ];
}
