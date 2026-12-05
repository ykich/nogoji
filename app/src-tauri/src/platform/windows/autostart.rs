//! Where nogoji.exe is, as far as the sign-in item cares (the decisions are
//! in `crate::login_item`), and the command the item runs. The registry
//! values themselves are in `runkey`.
//!
//! The item is registered only for nogoji.exe on a fixed local drive, not
//! in Downloads, Temp, a USB stick or a network share, and only in a
//! folder that is either
//! - its own folder right inside one of the program folders Windows names
//!   (`SHGetKnownFolderPath`), or the folder Tauri's per-user installer
//!   uses by default; or
//! - one with an `uninstall.exe` beside nogoji.exe, as the installer leaves
//!   in a folder the user chose on its folder page. That file proves no
//!   installer (the same user can put one there); it only says the folder
//!   was meant as an install folder. What makes any folder safe is the
//!   rule below.
//!
//! In every case nobody but the user, SYSTEM, Administrators and
//! TrustedInstaller may change the folder or anything right in it
//! (nogoji.exe, a DLL beside it), or move the folder away through a folder
//! above it, none of them may be a link, an app execution alias or any
//! other reparse point but a compressed or deduplicated file, and none
//! may be kept in sync by a cloud service: another user could
//! otherwise swap what runs at sign-in (`kept`). The folder may hold at
//! most 1000 entries, so all of them can be checked.
//!
//! The path checked and the path written are the same canonical one, and
//! it must be the path Windows started nogoji with (no `subst` drive,
//! junction or short 8.3 name in between). Reading, turning on and turning
//! off all need nogoji to run as the user signed in to this desktop
//! ([`account_check`]): started as administrator with another account's
//! password, its HKCU is that account's.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::core::{GUID, HSTRING};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    FOLDERID_UserProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

pub use self::account::account_check;
use self::kept::{install_kept, Kept};
pub use super::runkey::SignInItem;
use super::win32_path;

mod account;
mod kept;

/// The executable the bundle produces (the `[[bin]]` name in Cargo.toml,
/// which Tauri's installers use as `MAINBINARYNAME`).
const EXE_NAME: &str = "nogoji.exe";

/// The program folders an installed nogoji.exe may be under:
/// `%LOCALAPPDATA%\Programs`, `Program Files`, `Program Files (x86)`.
const PROGRAM_FOLDERS: [GUID; 3] = [
    FOLDERID_UserProgramFiles,
    FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
];

/// How many names nogoji.exe is below a program folder: in its own folder
/// right inside it, `<program folder>\<its folder>\nogoji.exe`.
const PROGRAM_FOLDER_DEPTH: usize = 2;

/// Tauri's NSIS installer in its default per-user mode installs to
/// `$LOCALAPPDATA\${PRODUCTNAME}` (installer.nsi of tauri-cli 2.12.6:
/// `StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"`), not under
/// `%LOCALAPPDATA%\Programs`. nogoji.exe sits right in it
/// (`%LOCALAPPDATA%\nogoji\nogoji.exe`, depth 1), not in a subfolder such
/// as `models`.
const NSIS_PER_USER_FOLDER: &str = "nogoji";
const NSIS_PER_USER_DEPTH: usize = 1;

/// The uninstaller Tauri's NSIS installer writes next to nogoji.exe
/// (installer.nsi: `WriteUninstaller "$INSTDIR\uninstall.exe"`). It marks
/// a folder the user chose on the installer's folder page
/// (`MUI_PAGE_DIRECTORY`), such as `D:\Apps\nogoji`.
const NSIS_UNINSTALLER: &str = "uninstall.exe";

/// `GetDriveTypeW`'s value for a fixed local disk. The windows crate has
/// it as `DRIVE_FIXED` in `Win32_System_WindowsProgramming`, a feature
/// not enabled for this one number.
const DRIVE_FIXED: u32 = 3;

/// Windows' classic path limit (`MAX_PATH`); a longer command is not
/// written to the Run key.
const MAX_PATH: usize = 260;

/// Why the sign-in item is not registered for this executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationProblem {
    /// Not where an installer puts it (downloaded, unpacked, a dev build).
    NotInstalled,
    /// On a network share or a drive that can be removed.
    NotLocal,
    /// Started through another name for its folder (a `subst` drive, a
    /// junction, a short 8.3 name), not the path it is installed at.
    OtherName,
    /// The path is too long for the Run value or has a character it
    /// cannot hold (see [`run_command`]).
    UnusablePath,
    /// In a folder other users may change, or move away from above.
    SharedFolder,
    /// nogoji runs as another account than the user signed in here.
    OtherAccount,
    /// There is no shell (Explorer) to ask who is signed in, e.g. while it
    /// restarts.
    UserUnknown,
    /// Some permission of the install folder could not be read: refused,
    /// but nothing was found unsafe, so an item already on is kept.
    PermissionsUnreadable,
    /// The install folder, a folder above it or a file in it is kept in
    /// sync by a cloud service (OneDrive and the like), which writes what
    /// others changed.
    SyncedFolder,
    /// The install folder holds too many entries to check them all.
    TooManyFiles,
}

impl LocationProblem {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotInstalled => {
                "サインイン時に起動するには、インストーラーで nogoji をインストールし、インストールされた nogoji.exe を名前を変えずに使ってください。ダウンロードしたフォルダなどに置いたままでは使えません。"
            }
            Self::NotLocal => {
                "nogoji がネットワークや取り外せるドライブにあるため、サインイン時に起動できません。"
            }
            Self::OtherName => {
                "nogoji が、インストールした場所とは別の名前の場所から起動されています。インストールした場所から起動し直してください。"
            }
            Self::UnusablePath => {
                "nogoji の場所が長すぎるか、使えない文字が入っているため、サインイン時に起動できません。"
            }
            Self::SharedFolder => {
                "nogoji をインストールしたフォルダは、このパソコンのほかのユーザーも書き換えられるため、サインイン時に起動できません。インストーラーが最初に示す場所にインストールし直してください。"
            }
            Self::OtherAccount => {
                "nogoji が、サインインしているユーザーとは別のアカウントで動いているため、サインイン時の起動を設定できません。管理者としてではなく、ふつうに nogoji を起動し直してください。"
            }
            Self::UserUnknown => {
                "サインインしているユーザーを確かめられなかったため、設定を変えられません。少し待ってからもう一度試してください。"
            }
            Self::PermissionsUnreadable => {
                "nogoji のフォルダの権限を確かめられなかったため、サインイン時に起動できません。少し待ってからもう一度試してください。"
            }
            Self::SyncedFolder => {
                "nogoji のフォルダは OneDrive などで同期されていて、ほかの人の変更も書き込まれるため、サインイン時に起動できません。インストーラーの既定の場所に入れ直してください。"
            }
            Self::TooManyFiles => {
                "nogoji のフォルダにファイルが多すぎるため、安全か確かめられません。インストーラーの既定の場所に入れ直してください。"
            }
        }
    }
}

/// `exe` is the canonical path of the running executable (`\\?\C:\…`), the
/// same one the Run value is then written with. `home` is not needed on
/// Windows: the folders come from Windows itself.
pub fn location_check(exe: &Path, _home: &Path) -> Result<(), LocationProblem> {
    account_check()?;
    // Before the name check, so a drive letter mapped to a share reads as
    // a share.
    local_drive(exe).ok_or(LocationProblem::NotLocal)?;
    run_command(exe).ok_or(LocationProblem::UnusablePath)?;
    let started = std::env::current_exe().map_err(|_| LocationProblem::NotInstalled)?;
    if !same_path(&started, exe) {
        return Err(LocationProblem::OtherName);
    }
    let marks = Marks {
        has_uninstaller,
        install_kept,
    };
    location_check_in(exe, &install_folders(), is_fixed_drive, &marks)
}

/// What the location rule asks of the file system, given so the tests
/// need no real files.
struct Marks<U, K> {
    /// The installer's uninstaller is in the folder.
    has_uninstaller: U,
    /// Whether other users can change the folder (see [`kept`]).
    install_kept: K,
}

/// The checks of [`location_check`] but the account, the command and the
/// start path, with the folders, the drive test and the marks given.
fn location_check_in<U: Fn(&Path) -> bool, K: Fn(&Path) -> Kept>(
    exe: &Path,
    folders: &[InstallFolder],
    is_fixed: impl Fn(char) -> bool,
    marks: &Marks<U, K>,
) -> Result<(), LocationProblem> {
    let drive = local_drive(exe).ok_or(LocationProblem::NotLocal)?;
    if !is_fixed(drive) {
        return Err(LocationProblem::NotLocal);
    }
    let named = exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(EXE_NAME));
    if !named || !only_plain_names(exe) {
        return Err(LocationProblem::NotInstalled);
    }
    let Some(folder) = exe.parent() else {
        return Err(LocationProblem::NotInstalled);
    };
    let in_known_folder = folders.iter().any(|known| known.holds(exe));
    if !in_known_folder && !(marks.has_uninstaller)(folder) {
        return Err(LocationProblem::NotInstalled);
    }
    match (marks.install_kept)(folder) {
        Kept::Yes => Ok(()),
        Kept::No => Err(LocationProblem::SharedFolder),
        Kept::Synced => Err(LocationProblem::SyncedFolder),
        Kept::TooMany => Err(LocationProblem::TooManyFiles),
        Kept::Unknown => Err(LocationProblem::PermissionsUnreadable),
    }
}

/// The command the Run value holds: the path in double quotes, so a space
/// in it (`Program Files`) cannot make Windows run another program first.
/// `None` for a path that cannot be written so: not a full path on a
/// drive letter, a `"` (not allowed in Windows names) or a `%` (which
/// could be read as a variable) in it, a name Windows would change (see
/// `win32_path`), or a quoted command of `MAX_PATH` UTF-16 units or more
/// (Windows' measure, not bytes).
pub fn run_command(exe: &Path) -> Option<String> {
    let mut parts = exe.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || parts.next() != Some(Component::RootDir)
    {
        return None;
    }
    let path = win32_path(exe)?.to_str()?;
    let command = format!("\"{path}\"");
    let plain = !path.contains(['"', '%']);
    (plain && command.encode_utf16().count() < MAX_PATH).then_some(command)
}

/// A folder an installed nogoji.exe may be in, canonical (`\\?\C:\…`, as
/// the executable's path is), and how many names below it the executable
/// is.
#[derive(Debug)]
struct InstallFolder {
    path: PathBuf,
    depth: usize,
}

impl InstallFolder {
    fn holds(&self, exe: &Path) -> bool {
        names_below(exe, &self.path) == Some(self.depth)
    }
}

/// The program folders and the per-user installer's folder. A folder
/// Windows cannot name, that does not exist, or that is reached through
/// another name (its canonical path differs) is left out.
fn install_folders() -> Vec<InstallFolder> {
    let programs = PROGRAM_FOLDERS
        .iter()
        .filter_map(known_folder)
        .map(|path| (path, PROGRAM_FOLDER_DEPTH));
    let per_user = known_folder(&FOLDERID_LocalAppData)
        .map(|local| (local.join(NSIS_PER_USER_FOLDER), NSIS_PER_USER_DEPTH));
    programs
        .chain(per_user)
        .filter_map(|(path, depth)| {
            let canonical = path.canonicalize().ok()?;
            same_path(&path, &canonical).then_some(InstallFolder {
                path: canonical,
                depth,
            })
        })
        .collect()
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: Windows allocates the string; it is copied, then freed with
    // CoTaskMemFree as the call requires.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(text.as_wide()));
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        Some(path)
    }
}

fn is_fixed_drive(drive: char) -> bool {
    // SAFETY: a plain query with a NUL-terminated root such as `C:\`.
    unsafe { GetDriveTypeW(&HSTRING::from(format!("{drive}:\\"))) == DRIVE_FIXED }
}

/// The installer's uninstaller is a plain file in `folder` (not a link or
/// a folder of that name).
fn has_uninstaller(folder: &Path) -> bool {
    folder
        .join(NSIS_UNINSTALLER)
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file())
}

/// The drive letter of a plain local path (`C:\…` or `\\?\C:\…`); `None`
/// for a network share (`\\server\…`), a device path or a relative one.
fn local_drive(path: &Path) -> Option<char> {
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(char::from(letter)),
            _ => None,
        },
        _ => None,
    }
}

/// After its drive and root, `path` is plain names only (no `..` or `.`).
fn only_plain_names(path: &Path) -> bool {
    path.components()
        .skip_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .all(|part| matches!(part, Component::Normal(_)))
}

/// How many plain names `path` goes below `folder` (`Some(0)`: the folder
/// itself), compared component by component ignoring case, so
/// `Programs2\` is not inside `Programs\`. `None` when it is not inside,
/// or goes on with `..` or `.`. Both must be in the same form (canonical).
fn names_below(path: &Path, folder: &Path) -> Option<usize> {
    let mut parts = path.components();
    let same = folder.components().all(|wanted| {
        parts
            .next()
            .is_some_and(|part| same_component(part, wanted))
    });
    let rest: Vec<Component> = parts.collect();
    (same && rest.iter().all(|part| matches!(part, Component::Normal(_)))).then_some(rest.len())
}

/// The same path, ignoring case and a `\\?\` before a drive letter. A
/// path Windows would read as another (see `win32_path`) is never the
/// same.
fn same_path(a: &Path, b: &Path) -> bool {
    let (Some(a), Some(b)) = (win32_path(a), win32_path(b)) else {
        return false;
    };
    a.components().count() == b.components().count()
        && a.components()
            .zip(b.components())
            .all(|(a, b)| same_component(a, b))
}

/// Simple lowercasing, not Windows' own case table: a name that only
/// Windows would call equal is treated as different, which refuses. The
/// executable's path is UTF-8 by then (`location_check` asks
/// [`run_command`] first, and `win32_path` rejects anything else); a name
/// that is not UTF-8 is never equal to anything, so no lossy conversion
/// can make two names match.
fn same_component(a: Component, b: Component) -> bool {
    match (a.as_os_str().to_str(), b.as_os_str().to_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
