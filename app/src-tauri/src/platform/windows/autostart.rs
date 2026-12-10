//! Where nogoji.exe is, as far as the sign-in item cares (the decisions are
//! in `crate::login_item`), and the command the item runs. The registry
//! values themselves are in `runkey`.
//!
//! The item is registered only for nogoji.exe on a fixed local drive, in
//! a folder the installer uses by default: its own folder right inside
//! one of the program folders Windows names (`SHGetKnownFolderPath`), or
//! the folder Tauri's per-user installer uses. Not in Downloads, Temp, a
//! USB stick, a network share or a folder the user picked on the
//! installer's folder page.
//!
//! There, too, nobody but the user, SYSTEM, Administrators and
//! TrustedInstaller may change the folder or anything right in it
//! (nogoji.exe, a DLL beside it), or move the folder away through a folder
//! above it, none of them may be a link, an app execution alias or any
//! other reparse point but a compressed or deduplicated file, and none
//! may be kept in sync by a cloud service: another user could
//! otherwise swap what runs at sign-in (`kept`). The folder may hold at
//! most 1000 entries, so all of them can be checked; nogoji.exe and what
//! Windows reads to start it (DLLs, a manifest) are checked first, and
//! always.
//!
//! An item already registered is removed at startup when that check of
//! the folder alone ([`unsafe_location`]) finds others may change it,
//! whatever the rest of the location check says: a folder that is not a
//! default one is refused for turning the item on, but says nothing about
//! whether an item already there is safe. Outside the default folders an
//! item is also removed when that check cannot finish (a permission it
//! cannot read, too many entries): it could not be turned on there now.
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
use super::{same_ignoring_case, win32_path};
use crate::log;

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
    /// Not the installed executable: renamed, or reached by a path with
    /// `..` or `.` in it.
    NotInstalled,
    /// Not in a folder the installer uses by default (downloaded,
    /// unpacked, a dev build, a folder picked on the installer's folder
    /// page). Says nothing about whether others may change it.
    NotDefaultFolder,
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
    /// but nothing was found unsafe. An item already there is kept in a
    /// default folder; outside one, the startup refresh removes it when
    /// it points here and the default folders are all known (see
    /// [`unsafe_location`]).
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
                "サインイン時に起動するには、インストールされた nogoji.exe を、名前を変えずにそのまま起動してください。"
            }
            Self::NotDefaultFolder => not_default_folder_message(),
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

/// The [`LocationProblem::NotDefaultFolder`] text, naming the per-user
/// default folder so it can be typed on the installer's folder page (a
/// reinstall after an uninstall that kept the app data goes back to the
/// folder it remembers). Built once: the folder does not change while
/// nogoji runs. Shown in the settings window only; the log names the
/// problem, never this text.
fn not_default_folder_message() -> &'static str {
    static MESSAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MESSAGE.get_or_init(|| {
        let folder = known_folder(&FOLDERID_LocalAppData)
            .map(|local| local.join(NSIS_PER_USER_FOLDER))
            .map_or_else(
                || format!("%LOCALAPPDATA%\\{NSIS_PER_USER_FOLDER}"),
                |path| path.display().to_string(),
            );
        not_default_folder_text(&folder)
    })
}

fn not_default_folder_text(folder: &str) -> String {
    format!(
        "nogoji がインストーラーの既定の場所にないため、サインイン時に起動できません。いったんアンインストールし、インストール先を次のフォルダにして入れ直してください: {folder}"
    )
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
    location_check_in(exe, &install_folders(), is_fixed_drive, install_kept)
}

/// At startup, for an item already registered for `exe` (the canonical
/// path of the running executable): the problem that makes it unsafe to
/// keep, found by the folder check alone, so no other problem (a renamed
/// exe, say) hides it.
/// - Others may change the folder ([`LocationProblem::SharedFolder`]) or
///   a sync service writes into it ([`LocationProblem::SyncedFolder`]).
/// - Outside the default folders, a folder that could not be checked to
///   the end (unreadable, too many entries) is
///   [`LocationProblem::NotDefaultFolder`]: such an item could not be
///   turned on now, and a sync client nogoji cannot detect may be behind
///   it. In a default folder that is `None`: the item is kept, as the
///   reason may pass. So is it when the default folders could not all be
///   named and resolved ([`known_install_folders`]): removing is not
///   undone, so a
///   passing failure there must not read as "not a default folder".
/// - `None` for a folder found safe, wherever it is.
pub fn unsafe_location(exe: &Path) -> Option<LocationProblem> {
    let folders = known_install_folders();
    if folders.is_none() {
        log::line("sign-in item: the default folders could not all be named and resolved");
    }
    unsafe_location_in(exe, folders.as_deref(), install_kept)
}

/// [`unsafe_location`] with the default folders (`None`: not known) and
/// the folder check given.
fn unsafe_location_in(
    exe: &Path,
    folders: Option<&[InstallFolder]>,
    install_kept: impl Fn(&Path) -> Kept,
) -> Option<LocationProblem> {
    let outside_default =
        || folders.is_some_and(|folders| !folders.iter().any(|known| known.holds(exe)));
    match install_kept(exe.parent()?) {
        Kept::No => Some(LocationProblem::SharedFolder),
        Kept::Synced => Some(LocationProblem::SyncedFolder),
        Kept::TooMany | Kept::Unknown if outside_default() => {
            Some(LocationProblem::NotDefaultFolder)
        }
        Kept::TooMany | Kept::Unknown | Kept::Yes => None,
    }
}

/// The checks of [`location_check`] but the account, the command and the
/// start path, with the folders, the drive test and the folder check
/// ([`kept`]) given, so the tests need no real files.
fn location_check_in(
    exe: &Path,
    folders: &[InstallFolder],
    is_fixed: impl Fn(char) -> bool,
    install_kept: impl Fn(&Path) -> Kept,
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
    if !folders.iter().any(|known| known.holds(exe)) {
        return Err(LocationProblem::NotDefaultFolder);
    }
    match install_kept(folder) {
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

/// What became of one default folder.
#[derive(Debug)]
enum DefaultFolder {
    /// It exists under its own name: its canonical path.
    Found(InstallFolder),
    /// It does not exist (`%LOCALAPPDATA%\nogoji` with no per-user
    /// install, say), or is reached through another name (its canonical
    /// path differs): never a default folder.
    NotThere,
    /// Windows could not name it, or its path could not be resolved.
    Unknown,
}

/// The program folders and the per-user installer's folder, each as a
/// [`DefaultFolder`]: the one list both [`install_folders`] and
/// [`known_install_folders`] read. Windows names a folder through
/// `lookup` and `canonicalize` resolves it, so the tests need neither.
fn default_folders_in(
    lookup: impl Fn(&GUID) -> Option<PathBuf>,
    canonicalize: impl Fn(&Path) -> std::io::Result<PathBuf>,
) -> Vec<DefaultFolder> {
    let programs = PROGRAM_FOLDERS
        .iter()
        .map(|id| (lookup(id), PROGRAM_FOLDER_DEPTH));
    let per_user = lookup(&FOLDERID_LocalAppData).map(|local| local.join(NSIS_PER_USER_FOLDER));
    programs
        .chain(std::iter::once((per_user, NSIS_PER_USER_DEPTH)))
        .map(|(path, depth)| {
            let Some(path) = path else {
                return DefaultFolder::Unknown;
            };
            match canonicalize(&path) {
                Ok(canonical) if same_path(&path, &canonical) => {
                    DefaultFolder::Found(InstallFolder {
                        path: canonical,
                        depth,
                    })
                }
                Ok(_) => DefaultFolder::NotThere,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    DefaultFolder::NotThere
                }
                Err(_) => DefaultFolder::Unknown,
            }
        })
        .collect()
}

/// The default folders found. One Windows cannot name or resolve is left
/// out too: turning the item on is refused for an exe there, which a
/// later try may pass.
fn install_folders() -> Vec<InstallFolder> {
    install_folders_in(known_folder, |path: &Path| path.canonicalize())
}

fn install_folders_in(
    lookup: impl Fn(&GUID) -> Option<PathBuf>,
    canonicalize: impl Fn(&Path) -> std::io::Result<PathBuf>,
) -> Vec<InstallFolder> {
    default_folders_in(lookup, canonicalize)
        .into_iter()
        .filter_map(|folder| match folder {
            DefaultFolder::Found(found) => Some(found),
            DefaultFolder::NotThere | DefaultFolder::Unknown => None,
        })
        .collect()
}

/// The default folders found, but `None` if any is
/// [`DefaultFolder::Unknown`]. For removing an item, where a folder
/// dropped by a passing failure would be read as "not a default folder".
fn known_install_folders() -> Option<Vec<InstallFolder>> {
    known_install_folders_in(known_folder, |path: &Path| path.canonicalize())
}

fn known_install_folders_in(
    lookup: impl Fn(&GUID) -> Option<PathBuf>,
    canonicalize: impl Fn(&Path) -> std::io::Result<PathBuf>,
) -> Option<Vec<InstallFolder>> {
    let mut folders = Vec::new();
    for folder in default_folders_in(lookup, canonicalize) {
        match folder {
            DefaultFolder::Found(found) => folders.push(found),
            DefaultFolder::NotThere => {}
            DefaultFolder::Unknown => return None,
        }
    }
    Some(folders)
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

/// Letter case ignored as the file system ignores it
/// ([`same_ignoring_case`]), so the Kelvin sign is not a `k` here either.
/// The executable's path is UTF-8 by then (`location_check` asks
/// [`run_command`] first, and `win32_path` rejects anything else); a name
/// that is not UTF-8 is never equal to anything, so no lossy conversion
/// can make two names match.
fn same_component(a: Component, b: Component) -> bool {
    match (a.as_os_str().to_str(), b.as_os_str().to_str()) {
        (Some(a), Some(b)) => same_ignoring_case(a, b),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
