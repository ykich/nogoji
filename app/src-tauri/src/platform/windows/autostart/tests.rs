use super::super::fs::{folders_above_are_kept, only_trusted_can_change, PathCheck};
use super::account::{shell_user, ShellUser};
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

/// A folder the user picked on the installer's folder page.
const CHOSEN: &str = r"\\?\D:\Apps\nogoji";
/// A folder in Program Files that an old installer left open to Users.
const OPEN_VENDOR: &str = r"\\?\C:\Program Files\OldVendor";
/// An installed folder whose permissions could not be read.
const UNREADABLE: &str = r"\\?\C:\Program Files\Unreadable";

fn check(exe: &str, fixed: bool) -> Result<(), LocationProblem> {
    let install_kept = |folder: &Path| {
        if folder == Path::new(UNREADABLE) {
            Kept::Unknown
        } else if folder.starts_with(OPEN_VENDOR) {
            Kept::No
        } else {
            Kept::Yes
        }
    };
    location_check_in(Path::new(exe), &folders(), |_| fixed, install_kept)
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
        Err(LocationProblem::NotDefaultFolder)
    );
    assert_eq!(
        check(r"\\?\C:\Program Files\nogoji.exe", true),
        Err(LocationProblem::NotDefaultFolder)
    );
    assert_eq!(
        check(r"\\?\C:\Program Files\a\b\nogoji.exe", true),
        Err(LocationProblem::NotDefaultFolder)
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
fn a_folder_chosen_in_the_installer_is_not_a_default_one() {
    assert_eq!(
        check(&format!(r"{CHOSEN}\nogoji.exe"), true),
        Err(LocationProblem::NotDefaultFolder)
    );
    assert_eq!(
        check(&format!(r"{CHOSEN}\nogoji.exe"), false),
        Err(LocationProblem::NotLocal)
    );
}

/// The uninstaller once let a picked folder pass; it no longer counts. A
/// real folder with nogoji.exe and uninstall.exe, both only the user's.
#[test]
fn a_folder_with_only_the_uninstaller_is_refused() {
    let folder = TempFolder::new("uninstaller");
    let exe = folder.0.join("nogoji.exe");
    std::fs::write(&exe, b"").expect("exe");
    std::fs::write(folder.0.join("uninstall.exe"), b"").expect("uninstaller");
    assert_eq!(install_kept(&folder.0), Kept::Yes);
    assert_eq!(
        location_check_in(&exe, &install_folders(), |_| true, install_kept),
        Err(LocationProblem::NotDefaultFolder)
    );
}

#[test]
fn a_default_folder_other_users_may_change_is_refused() {
    assert_eq!(
        check(&format!(r"{OPEN_VENDOR}\nogoji.exe"), true),
        Err(LocationProblem::SharedFolder)
    );
}

#[test]
fn permissions_that_cannot_be_read_refuse_without_calling_it_shared() {
    assert_eq!(
        check(&format!(r"{UNREADABLE}\nogoji.exe"), true),
        Err(LocationProblem::PermissionsUnreadable)
    );
}

#[test]
fn each_finding_on_the_folder_has_its_own_problem() {
    let exe = Path::new(r"\\?\C:\Program Files\nogoji\nogoji.exe");
    for (kept, expected) in [
        (Kept::Yes, Ok(())),
        (Kept::No, Err(LocationProblem::SharedFolder)),
        (Kept::Synced, Err(LocationProblem::SyncedFolder)),
        (Kept::TooMany, Err(LocationProblem::TooManyFiles)),
        (Kept::Unknown, Err(LocationProblem::PermissionsUnreadable)),
    ] {
        assert_eq!(
            location_check_in(exe, &folders(), |_| true, |_: &Path| kept),
            expected,
            "{kept:?}"
        );
    }
}

/// What the folder check alone makes of an item already there: in a
/// default folder and outside one.
#[test]
fn which_folders_make_an_item_unsafe_to_keep() {
    let default = r"\\?\C:\Program Files\nogoji\nogoji.exe";
    let picked = &format!(r"{CHOSEN}\nogoji.exe");
    for (exe, kept, expected) in [
        // Others or a sync service may change it: wherever it is.
        (default, Kept::No, Some(LocationProblem::SharedFolder)),
        (picked, Kept::No, Some(LocationProblem::SharedFolder)),
        (default, Kept::Synced, Some(LocationProblem::SyncedFolder)),
        (picked, Kept::Synced, Some(LocationProblem::SyncedFolder)),
        // Not checked to the end: kept in a default folder, where the
        // reason may pass; removed outside one.
        (default, Kept::TooMany, None),
        (default, Kept::Unknown, None),
        (
            picked,
            Kept::TooMany,
            Some(LocationProblem::NotDefaultFolder),
        ),
        (
            picked,
            Kept::Unknown,
            Some(LocationProblem::NotDefaultFolder),
        ),
        // Safe: kept wherever it is.
        (default, Kept::Yes, None),
        (picked, Kept::Yes, None),
    ] {
        let exe = Path::new(exe);
        let asked = std::cell::RefCell::new(Vec::new());
        let found = unsafe_location_in(exe, Some(&folders()), |folder: &Path| {
            asked.borrow_mut().push(folder.to_path_buf());
            kept
        });
        assert_eq!(found, expected, "{} {kept:?}", exe.display());
        // The folder nogoji.exe is in, and nothing else.
        assert_eq!(
            *asked.borrow(),
            [exe.parent().expect("a folder").to_path_buf()]
        );
    }
}

/// When the default folders could not all be named, an item that could
/// not be checked is kept wherever it is: removing it is not undone.
#[test]
fn an_unchecked_item_is_kept_when_the_default_folders_are_not_known() {
    let picked = PathBuf::from(format!(r"{CHOSEN}\nogoji.exe"));
    for kept in [Kept::TooMany, Kept::Unknown] {
        assert_eq!(unsafe_location_in(&picked, None, |_: &Path| kept), None);
    }
    // What others may change is still unsafe.
    assert_eq!(
        unsafe_location_in(&picked, None, |_: &Path| Kept::No),
        Some(LocationProblem::SharedFolder)
    );
}

#[test]
fn the_default_folders_are_all_named_on_this_pc() {
    let folders = known_install_folders().expect("every default folder named");
    assert!(
        folders
            .iter()
            .any(|folder| folder.depth == PROGRAM_FOLDER_DEPTH
                && folder.path.ends_with("Program Files")),
        "{folders:?}"
    );
}

/// Where Windows names each default folder in the tests below.
fn named(id: &GUID) -> Option<PathBuf> {
    let path = if *id == FOLDERID_UserProgramFiles {
        r"C:\Users\someone\AppData\Local\Programs"
    } else if *id == FOLDERID_ProgramFiles {
        r"C:\Program Files"
    } else if *id == FOLDERID_ProgramFilesX86 {
        r"C:\Program Files (x86)"
    } else if *id == FOLDERID_LocalAppData {
        r"C:\Users\someone\AppData\Local"
    } else {
        return None;
    };
    Some(PathBuf::from(path))
}

/// Every default folder but the one with `id` is named.
fn named_but(id: GUID) -> impl Fn(&GUID) -> Option<PathBuf> {
    move |asked: &GUID| (*asked != id).then(|| named(asked)).flatten()
}

/// Resolves each path to its own verbatim form, but `failing` to `kind`.
fn resolve_but(
    failing: &'static str,
    kind: std::io::ErrorKind,
) -> impl Fn(&Path) -> std::io::Result<PathBuf> {
    move |path: &Path| {
        if path == Path::new(failing) {
            Err(std::io::Error::from(kind))
        } else {
            Ok(PathBuf::from(format!(r"\\?\{}", path.display())))
        }
    }
}

/// Resolves each path to its own verbatim form, but `moved` to another
/// folder.
fn resolve_elsewhere(moved: &'static str) -> impl Fn(&Path) -> std::io::Result<PathBuf> {
    move |path: &Path| {
        if path == Path::new(moved) {
            Ok(PathBuf::from(r"\\?\D:\Elsewhere"))
        } else {
            resolve_but(NOTHING_FAILS, std::io::ErrorKind::NotFound)(path)
        }
    }
}

const NOTHING_FAILS: &str = r"Z:\none";

/// The known folders in the order they are listed, and the path each
/// default folder has before it is resolved.
const IDS: [GUID; 4] = [
    FOLDERID_UserProgramFiles,
    FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
    FOLDERID_LocalAppData,
];
const NAMED: [&str; 4] = [
    r"C:\Users\someone\AppData\Local\Programs",
    r"C:\Program Files",
    r"C:\Program Files (x86)",
    r"C:\Users\someone\AppData\Local\nogoji",
];

/// Each folder's path and depth, to compare.
fn listed(folders: &[InstallFolder]) -> Vec<(PathBuf, usize)> {
    folders
        .iter()
        .map(|folder| (folder.path.clone(), folder.depth))
        .collect()
}

/// Every default folder by its canonical path and depth, but the one at
/// `left_out` (`None`: all).
fn found_but(left_out: Option<usize>) -> Vec<(PathBuf, usize)> {
    let depths = [
        PROGRAM_FOLDER_DEPTH,
        PROGRAM_FOLDER_DEPTH,
        PROGRAM_FOLDER_DEPTH,
        NSIS_PER_USER_DEPTH,
    ];
    NAMED
        .iter()
        .zip(depths)
        .enumerate()
        .filter(|(index, _)| Some(*index) != left_out)
        .map(|(_, (path, depth))| (PathBuf::from(format!(r"\\?\{path}")), depth))
        .collect()
}

#[test]
fn each_default_folder_found_is_kept_by_its_canonical_path() {
    let resolve = resolve_but(NOTHING_FAILS, std::io::ErrorKind::NotFound);
    let known = known_install_folders_in(named, &resolve).expect("all named");
    assert_eq!(listed(&known), found_but(None));
    assert_eq!(
        listed(&install_folders_in(named, &resolve)),
        found_but(None)
    );
}

#[test]
fn a_folder_windows_cannot_name_makes_the_list_unknown() {
    let resolve = resolve_but(NOTHING_FAILS, std::io::ErrorKind::NotFound);
    for (index, id) in IDS.into_iter().enumerate() {
        assert!(known_install_folders_in(named_but(id), &resolve).is_none());
        // Turning the item on reads the others, as before.
        assert_eq!(
            listed(&install_folders_in(named_but(id), &resolve)),
            found_but(Some(index))
        );
    }
}

#[test]
fn a_folder_that_cannot_be_resolved_makes_the_list_unknown() {
    for kind in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::Other,
    ] {
        for (index, path) in NAMED.into_iter().enumerate() {
            let resolve = resolve_but(path, kind);
            assert!(known_install_folders_in(named, &resolve).is_none());
            assert_eq!(
                listed(&install_folders_in(named, &resolve)),
                found_but(Some(index))
            );
        }
    }
}

#[test]
fn a_missing_folder_is_left_out() {
    for (index, path) in NAMED.into_iter().enumerate() {
        let resolve = resolve_but(path, std::io::ErrorKind::NotFound);
        let known = known_install_folders_in(named, &resolve).expect("all named");
        assert_eq!(listed(&known), found_but(Some(index)));
        assert_eq!(
            listed(&install_folders_in(named, &resolve)),
            found_but(Some(index))
        );
    }
}

#[test]
fn a_folder_reached_through_another_name_is_left_out() {
    for (index, path) in NAMED.into_iter().enumerate() {
        let resolve = resolve_elsewhere(path);
        let known = known_install_folders_in(named, &resolve).expect("all named");
        assert_eq!(listed(&known), found_but(Some(index)));
        assert_eq!(
            listed(&install_folders_in(named, &resolve)),
            found_but(Some(index))
        );
    }
}

/// A folder left out as not there does not hide one that failed.
#[test]
fn a_failure_is_unknown_beside_a_folder_left_out() {
    let resolve = |path: &Path| {
        if path == Path::new(NAMED[3]) {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        } else {
            resolve_elsewhere(NAMED[1])(path)
        }
    };
    assert!(known_install_folders_in(named, resolve).is_none());
}

/// The real folder check, on a folder that is not a default one: an exe
/// next to a file others may change.
#[test]
fn an_unsafe_folder_is_found_without_the_default_folder_rule() {
    let folder = TempFolder::new("unsafe");
    let exe = folder.0.join("nogoji.exe");
    std::fs::write(&exe, b"").expect("exe");
    assert_eq!(unsafe_location(&exe), None);
    super::super::fs::testing::open_to_others(&exe);
    assert_eq!(unsafe_location(&exe), Some(LocationProblem::SharedFolder));
}

#[test]
fn a_file_others_may_change_beside_nogoji_makes_the_folder_unkept() {
    let folder = TempFolder::new("beside");
    std::fs::write(folder.0.join("nogoji.exe"), b"").expect("exe");
    assert_eq!(install_kept(&folder.0), Kept::Yes);
    // A DLL another user could replace, right beside nogoji.exe.
    let dll = folder.0.join("version.dll");
    std::fs::write(&dll, b"").expect("dll");
    super::super::fs::testing::open_to_others(&dll);
    assert_eq!(install_kept(&folder.0), Kept::No);
}

#[test]
fn only_a_folder_others_cannot_change_counts_as_kept() {
    let folder = TempFolder::new("kept");
    let exe = folder.0.join("nogoji.exe");
    std::fs::write(&exe, b"").expect("file");
    // A temp folder under the user's profile: only the user, SYSTEM and
    // Administrators.
    assert_eq!(
        only_trusted_can_change(&folder.0).ok(),
        Some(PathCheck::Kept)
    );
    assert_eq!(only_trusted_can_change(&exe).ok(), Some(PathCheck::Kept));
    super::super::fs::testing::open_to_others(&exe);
    assert_eq!(only_trusted_can_change(&exe).ok(), Some(PathCheck::Open));
    super::super::fs::testing::open_to_others(&folder.0);
    assert_eq!(
        only_trusted_can_change(&folder.0).ok(),
        Some(PathCheck::Open)
    );
}

#[test]
fn a_conditional_entry_counts_by_its_rights() {
    let folder = TempFolder::new("conditional");
    let exe = folder.0.join("nogoji.exe");
    std::fs::write(&exe, b"").expect("file");
    // Read only, as app packages give on Program Files folders: kept.
    super::super::fs::testing::conditional_for_others(&exe, "0x1200a9");
    assert_eq!(only_trusted_can_change(&exe).ok(), Some(PathCheck::Kept));
    // Write, whatever the condition: not kept.
    super::super::fs::testing::conditional_for_others(&exe, "0x1301bf");
    assert_eq!(only_trusted_can_change(&exe).ok(), Some(PathCheck::Open));
}

#[test]
fn a_folder_others_can_move_away_from_above_is_not_kept() {
    let parent = TempFolder::new("above");
    let folder = parent.0.join("nogoji");
    std::fs::create_dir(&folder).expect("folder");
    // Up to the drive's root, as Windows sets them: the root's own
    // entries and the inherit-only ones are not counted.
    assert!(all_kept(&folders_above_are_kept(&folder)));
    // Others may delete or rename what is in the folder above.
    super::super::fs::testing::open_to_others(&parent.0);
    let above = folders_above_are_kept(&folder);
    assert_eq!(above[0].as_ref().ok(), Some(&PathCheck::Open));
    // The folders further up are still checked.
    assert_eq!(above.len(), folder.ancestors().count() - 1);
    assert!(all_kept(&above[1..]));
}

/// Every folder above was read and is kept.
fn all_kept(above: &[std::io::Result<PathCheck>]) -> bool {
    above
        .iter()
        .all(|found| matches!(found, Ok(PathCheck::Kept)))
}

#[test]
fn a_link_right_in_the_install_folder_is_refused_as_shared() {
    let folder = TempFolder::new("link");
    let exe = folder.0.join("nogoji.exe");
    std::fs::write(&exe, b"").expect("exe");
    // The test folder taken as a default one, nogoji.exe right in it.
    let default = [InstallFolder {
        path: folder.0.clone(),
        depth: 1,
    }];
    assert_eq!(
        location_check_in(&exe, &default, |_| true, install_kept),
        Ok(())
    );
    // A junction beside nogoji.exe, to a folder of the user's own.
    let elsewhere = TempFolder::new("link-target");
    super::super::fs::testing::junction(&folder.0.join("resources"), &elsewhere.0);
    assert_eq!(
        location_check_in(&exe, &default, |_| true, install_kept),
        Err(LocationProblem::SharedFolder)
    );
}

#[test]
fn the_test_runs_as_the_signed_in_user() {
    // A machine without a desktop shell (a CI runner may have none) has
    // nobody to compare with; then only that answer is allowed.
    match shell_user() {
        ShellUser::NoShell => assert_eq!(account_check(), Err(LocationProblem::UserUnknown)),
        user => {
            assert_eq!(user, ShellUser::Same);
            assert_eq!(account_check(), Ok(()));
        }
    }
}

/// Not a check of nogoji's code but of this PC: prints how the folder
/// rule judges the programs already installed for this user and for all
/// users, so a real per-user install can be seen to pass. Folder names
/// stay on this console. Run with `--ignored --nocapture`.
#[test]
#[ignore = "inspects the programs installed on this PC"]
fn installed_programs_on_this_pc() {
    let mut roots: Vec<PathBuf> = install_folders()
        .into_iter()
        .filter(|folder| folder.depth == PROGRAM_FOLDER_DEPTH)
        .map(|folder| folder.path)
        .collect();
    roots.extend(known_folder(&FOLDERID_LocalAppData).and_then(|local| local.canonicalize().ok()));
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let (mut kept, mut open) = (0, Vec::new());
        for folder in entries.flatten().map(|entry| entry.path()) {
            let exe = std::fs::read_dir(&folder).ok().and_then(|files| {
                files
                    .flatten()
                    .map(|file| file.path())
                    .find(|file| file.extension().is_some_and(|ext| ext == "exe"))
            });
            if exe.is_none() {
                continue;
            }
            if install_kept(&folder) == Kept::Yes {
                kept += 1;
            } else {
                let name = folder
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                // Which check refused: the folder itself, the folders above
                // (as install_kept asks), or else an entry in it.
                let above: Vec<_> = folders_above_are_kept(&folder)
                    .into_iter()
                    .map(|found| found.map_err(|error| error.kind()))
                    .collect();
                let why = (
                    only_trusted_can_change(&folder).map_err(|error| error.kind()),
                    above,
                    install_kept(&folder),
                );
                open.push(format!("{name:?} {why:?}"));
            }
        }
        eprintln!(
            "{}: {kept} kept, {} open {open:?}",
            root.display(),
            open.len()
        );
    }
}

/// A new folder in Temp, removed with what is in it when dropped (also
/// after a failed assert).
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .expect("temp folder")
            .join(format!("nogoji-autostart-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("folder");
        Self(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        // A test folder in Temp only; failing to remove it is left for
        // Windows' own Temp cleanup.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn only_the_bundles_exe_name_passes() {
    assert_eq!(
        check(r"\\?\C:\Program Files\nogoji\NOGOJI.EXE", true),
        Ok(())
    );
    assert_eq!(
        check(r"\\?\C:\Program Files\nogoji\other.exe", true),
        Err(LocationProblem::NotInstalled)
    );
    assert_eq!(
        check(&format!(r"{CHOSEN}\nogoji-app.exe"), true),
        Err(LocationProblem::NotInstalled)
    );
}

#[test]
fn a_way_out_of_the_folder_never_passes() {
    assert!(!only_plain_names(Path::new(
        r"\\?\D:\Apps\nogoji\..\nogoji.exe"
    )));
    assert!(only_plain_names(Path::new(
        r"\\?\D:\Apps\nogoji\nogoji.exe"
    )));
    assert!(only_plain_names(Path::new(r"C:\nogoji.exe")));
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
    // Without \\?\ Windows would drop the dot and the space.
    assert_eq!(run_command(Path::new(r"\\?\C:\Apps.\nogoji.exe")), None);
    assert_eq!(run_command(Path::new(r"\\?\C:\Apps \nogoji.exe")), None);
    // Relative to the drive's current folder, or a `%` read as a variable.
    assert_eq!(run_command(Path::new(r"C:nogoji.exe")), None);
    assert_eq!(run_command(Path::new(r"C:\%TEMP%\nogoji.exe")), None);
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
    assert!(!same(r"C:\Apps\nogoji", r"\\?\C:\Apps.\nogoji"));
    // The Kelvin sign lowercases to `k`, but Windows keeps the two apart,
    // either way round.
    assert!(!same(r"C:\Kit\nogoji", "C:\\\u{212A}it\\nogoji"));
    assert!(!same("C:\\\u{212A}it\\nogoji", r"C:\kit\nogoji"));
    assert!(same(r"C:\ÄÖ\nogoji", r"c:\äö\NOGOJI"));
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
fn a_downloaded_exe_is_not_in_a_default_folder() {
    let temp = std::env::temp_dir().canonicalize().expect("temp folder");
    let exe = temp.join("nogoji").join("nogoji.exe");
    assert_eq!(
        location_check_in(&exe, &install_folders(), |_| true, |_: &Path| Kept::Yes),
        Err(LocationProblem::NotDefaultFolder)
    );
}

#[test]
fn the_not_default_folder_text_names_the_folder_to_install_to() {
    let folder = r"C:\Users\someone\AppData\Local\nogoji";
    let text = not_default_folder_text(folder);
    assert!(text.contains("いったんアンインストールし"), "{text}");
    let ending = format!("次のフォルダにして入れ直してください: {folder}");
    assert!(text.ends_with(&ending), "{text}");
    // The real one names this user's folder, not a `\\?\` path.
    let real = LocationProblem::NotDefaultFolder.message();
    assert!(real.ends_with(r"\nogoji"), "{real}");
    assert!(!real.contains(r"\\?\"), "{real}");
    // Resolved through Windows, not the `%LOCALAPPDATA%` fallback.
    assert!(!real.contains('%'), "{real}");
}
