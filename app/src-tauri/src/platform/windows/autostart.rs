//! Where nogoji.exe is, as far as the sign-in item cares (the decisions are
//! in `crate::login_item`), the command the item runs, and whether this
//! nogoji may change it.
//!
//! The item is the value [`RUN_VALUE_NAME`] under HKCU's [`RUN_KEY`],
//! written by `crate::login_item::os` with the quoted path from
//! [`run_command`]. It is registered only for an installed nogoji: right
//! inside one of the program folders Windows names
//! (`SHGetKnownFolderPath`), or the folder Tauri's per-user installer
//! uses, on a fixed local drive; not in Downloads, Temp, a USB stick or a
//! network share. The path checked and the path written are the same
//! canonical one, and it must be the path Windows started nogoji with
//! (no `subst` drive, junction or short 8.3 name in between).

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::core::{GUID, HSTRING};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_ANY};
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    FOLDERID_UserProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

use super::drive::this_process_is_elevated;
use super::win32_path;

/// The name of the Run value (no existing Windows users: no migration).
pub const RUN_VALUE_NAME: &str = "nogoji";

/// The key auto-launch writes the value under, in HKCU.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The program folders an installed nogoji.exe is under:
/// `%LOCALAPPDATA%\Programs`, `Program Files`, `Program Files (x86)`.
const PROGRAM_FOLDERS: [GUID; 3] = [
    FOLDERID_UserProgramFiles,
    FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
];

/// Installers put nogoji.exe in its own folder right inside a program
/// folder: `<program folder>\nogoji\nogoji.exe`.
const PROGRAM_FOLDER_DEPTH: usize = 2;

/// Tauri's NSIS installer in its default per-user mode installs to
/// `$LOCALAPPDATA\${PRODUCTNAME}` (installer.nsi of tauri-cli 2.12.6:
/// `StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"`), not under
/// `%LOCALAPPDATA%\Programs`; nogoji.exe sits right in it
/// ([`NSIS_PER_USER_DEPTH`]), not in a subfolder such as `models`.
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
    /// Not where an installer puts it (downloaded, unpacked, a dev build).
    NotInstalled,
    /// On a network share or a drive that can be removed.
    NotLocal,
    /// Started through another name for its folder (a `subst` drive, a
    /// junction, a short 8.3 name), not the path it is installed at.
    OtherName,
}

impl LocationProblem {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotInstalled => {
                "サインイン時に起動するには、インストーラーで nogoji をインストールしてください。ダウンロードしたフォルダなどに置いたままでは使えません。"
            }
            Self::NotLocal => {
                "nogoji がネットワークや取り外せるドライブにあるため、サインイン時に起動できません。"
            }
            Self::OtherName => {
                "nogoji が、インストールした場所とは別の名前の場所から起動されています。インストールした場所から起動し直してください。"
            }
        }
    }
}

/// Shown when an elevated nogoji is asked to change the item: auto-launch
/// would also delete the HKLM value, and HKCU may be another account's.
pub const ELEVATED_MESSAGE: &str =
    "管理者として実行している nogoji からは、サインイン時の起動を変更できません。ふつうに起動し直してください。";

/// `exe` is the canonical path of the running executable (`\\?\C:\…`).
/// `home` is not needed on Windows: the folders come from Windows itself.
pub fn location_check(exe: &Path, _home: &Path) -> Result<(), LocationProblem> {
    // First, so a drive letter mapped to a share reads as a share.
    local_drive(exe).ok_or(LocationProblem::NotLocal)?;
    let started = std::env::current_exe().map_err(|_| LocationProblem::NotInstalled)?;
    if !same_path(&started, exe) {
        return Err(LocationProblem::OtherName);
    }
    location_check_in(exe, &install_folders(), is_fixed_drive)
}

/// The checks of [`location_check`] but the start path, with the folders
/// and the drive test given.
fn location_check_in(
    exe: &Path,
    folders: &[InstallFolder],
    is_fixed: impl Fn(char) -> bool,
) -> Result<(), LocationProblem> {
    let drive = local_drive(exe).ok_or(LocationProblem::NotLocal)?;
    if !is_fixed(drive) {
        return Err(LocationProblem::NotLocal);
    }
    if folders.iter().any(|folder| folder.holds(exe)) {
        Ok(())
    } else {
        Err(LocationProblem::NotInstalled)
    }
}

/// The command the Run value holds: the path in double quotes, so a space
/// in it (`Program Files`) cannot make Windows run another program first.
/// `None` for a path that cannot be written so: not on a drive letter, a
/// `"` in it (not allowed in Windows names), or a quoted command of
/// `MAX_PATH` UTF-16 units or more (Windows' measure, not bytes).
pub fn run_command(exe: &Path) -> Option<String> {
    let Some(Component::Prefix(prefix)) = exe.components().next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
        return None;
    }
    let path = win32_path(exe)?.to_str()?;
    let command = format!("\"{path}\"");
    (!path.contains('"') && command.encode_utf16().count() < MAX_PATH).then_some(command)
}

/// The Run value exists in HKCU (whatever command it holds). auto-launch's
/// own check also counts a value in HKLM, which nogoji never writes.
pub fn run_value_exists() -> Result<bool, String> {
    // SAFETY: a plain query of a value's presence: no buffers are passed.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(RUN_VALUE_NAME),
            RRF_RT_ANY,
            None,
            None,
            None,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        // Only the OS's words: the caller says what could not be read.
        other => Err(windows::core::Error::from(other.to_hresult()).message()),
    }
}

/// `Err` with [`ELEVATED_MESSAGE`] when nogoji runs as administrator.
pub fn changes_allowed() -> Result<(), String> {
    if this_process_is_elevated() {
        Err(ELEVATED_MESSAGE.to_owned())
    } else {
        Ok(())
    }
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

/// The same path, ignoring case and a `\\?\` before a drive letter.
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
/// Windows would call equal is treated as different, which refuses.
fn same_component(a: Component, b: Component) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAMS: &str = r"\\?\C:\Users\someone\AppData\Local\Programs";

    #[test]
    fn only_a_path_below_the_folder_counts_and_how_deep() {
        let folder = Path::new(PROGRAMS);
        let below = |exe: &str| names_below(Path::new(exe), folder);
        assert_eq!(below(&format!(r"{PROGRAMS}\nogoji\nogoji.exe")), Some(2));
        // Case does not matter on Windows.
        assert_eq!(
            below(r"\\?\c:\users\SOMEONE\appdata\local\programs\nogoji\nogoji.exe"),
            Some(2)
        );
        // A sibling whose name starts the same is not inside.
        assert_eq!(below(&format!(r"{PROGRAMS}2\nogoji\nogoji.exe")), None);
        assert_eq!(
            below(r"\\?\C:\Users\someone\Downloads\nogoji\nogoji.exe"),
            None
        );
        assert_eq!(below(PROGRAMS), Some(0));
        assert_eq!(below(&format!(r"{PROGRAMS}\..\nogoji.exe")), None);
        // Another form of the same path is not compared (both canonical).
        assert_eq!(
            below(r"C:\Users\someone\AppData\Local\Programs\nogoji\nogoji.exe"),
            None
        );
    }

    fn folders() -> Vec<InstallFolder> {
        vec![
            InstallFolder {
                path: PathBuf::from(r"\\?\C:\Program Files"),
                depth: PROGRAM_FOLDER_DEPTH,
            },
            InstallFolder {
                path: PathBuf::from(r"\\?\C:\Users\someone\AppData\Local\nogoji"),
                depth: NSIS_PER_USER_DEPTH,
            },
        ]
    }

    fn check(exe: &str, fixed: bool) -> Result<(), LocationProblem> {
        location_check_in(Path::new(exe), &folders(), |_| fixed)
    }

    #[test]
    fn an_installed_exe_passes_only_where_its_installer_puts_it() {
        assert_eq!(
            check(r"\\?\C:\Program Files\nogoji\nogoji.exe", true),
            Ok(())
        );
        assert_eq!(
            check(
                r"\\?\C:\Users\someone\AppData\Local\nogoji\nogoji.exe",
                true
            ),
            Ok(())
        );
        // Too deep or not deep enough.
        assert_eq!(
            check(
                r"\\?\C:\Users\someone\AppData\Local\nogoji\models\nogoji.exe",
                true
            ),
            Err(LocationProblem::NotInstalled)
        );
        assert_eq!(
            check(r"\\?\C:\Program Files\nogoji.exe", true),
            Err(LocationProblem::NotInstalled)
        );
        assert_eq!(
            check(r"\\?\C:\Program Files\a\b\nogoji.exe", true),
            Err(LocationProblem::NotInstalled)
        );
        // In the right place on a removable drive, or on a share.
        assert_eq!(
            check(r"\\?\C:\Program Files\nogoji\nogoji.exe", false),
            Err(LocationProblem::NotLocal)
        );
        assert_eq!(
            check(r"\\?\UNC\server\share\nogoji\nogoji.exe", true),
            Err(LocationProblem::NotLocal)
        );
    }

    #[test]
    fn only_a_local_drive_letter_counts() {
        assert_eq!(local_drive(Path::new(r"\\?\D:\Apps\nogoji.exe")), Some('D'));
        assert_eq!(local_drive(Path::new(r"C:\Apps\nogoji.exe")), Some('C'));
        assert_eq!(local_drive(Path::new(r"\\server\share\nogoji.exe")), None);
        assert_eq!(
            local_drive(Path::new(r"\\?\UNC\server\share\nogoji.exe")),
            None
        );
        assert_eq!(local_drive(Path::new(r"nogoji.exe")), None);
    }

    #[test]
    fn the_run_command_is_the_quoted_plain_path() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\nogoji\nogoji.exe")).as_deref(),
            Some(r#""C:\Program Files\nogoji\nogoji.exe""#)
        );
        assert_eq!(
            run_command(Path::new(
                r"\\?\C:\Users\someone\AppData\Local\nogoji\nogoji.exe"
            ))
            .as_deref(),
            Some(r#""C:\Users\someone\AppData\Local\nogoji\nogoji.exe""#)
        );
    }

    #[test]
    fn a_path_the_run_key_cannot_hold_gives_no_command() {
        assert_eq!(
            run_command(Path::new(r"\\?\UNC\server\share\nogoji.exe")),
            None
        );
        assert_eq!(run_command(Path::new(r"\\server\share\nogoji.exe")), None);
        assert_eq!(run_command(Path::new(r"\\?\GLOBALROOT\x\nogoji.exe")), None);
        assert_eq!(run_command(Path::new(r"nogoji.exe")), None);
        let long = format!(r"C:\{}\nogoji.exe", "a".repeat(MAX_PATH));
        assert_eq!(run_command(Path::new(&long)), None);
    }

    #[test]
    fn the_length_limit_counts_characters_as_windows_does() {
        // 200 kanji: 600 bytes in UTF-8, 200 units in UTF-16.
        let japanese = format!(r"C:\{}\nogoji.exe", "漢".repeat(200));
        assert!(run_command(Path::new(&japanese)).is_some());
        // The quotes count: 258 units of path give a 260-unit command.
        let edge = format!(r"C:\{}", "a".repeat(255));
        assert_eq!(edge.encode_utf16().count(), 258);
        assert_eq!(run_command(Path::new(&edge)), None);
        assert!(run_command(Path::new(&edge[..edge.len() - 1])).is_some());
    }

    #[test]
    fn the_same_path_ignores_case_and_the_verbatim_prefix_only() {
        let same = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
        assert!(same(
            r"C:\Program Files\nogoji",
            r"\\?\c:\program files\NOGOJI"
        ));
        assert!(!same(r"C:\PROGRA~1\nogoji", r"\\?\C:\Program Files\nogoji"));
        assert!(!same(r"S:\nogoji", r"\\?\C:\Program Files\nogoji"));
        assert!(!same(r"C:\Program Files", r"C:\Program Files\nogoji"));
    }

    #[test]
    fn the_program_folders_are_found_on_this_pc() {
        let folders = install_folders();
        assert!(
            folders
                .iter()
                .any(|folder| folder.depth == PROGRAM_FOLDER_DEPTH
                    && folder.path.ends_with("Program Files")),
            "{folders:?}"
        );
        assert!(folders
            .iter()
            .all(|folder| local_drive(&folder.path).is_some()));
    }

    #[test]
    fn a_downloaded_exe_is_not_installed() {
        let temp = std::env::temp_dir().canonicalize().expect("temp folder");
        let exe = temp.join("nogoji").join("nogoji.exe");
        assert_eq!(
            location_check_in(&exe, &install_folders(), |_| true),
            Err(LocationProblem::NotInstalled)
        );
    }
}
