//! Where nogoji.app is, as far as the login item cares (the decisions are
//! in `crate::login_item`). Pure: the executable path and the home folder
//! are passed in.
//!
//! The LaunchAgent plist stores the executable's absolute path, unescaped
//! (auto-launch 0.6 writes it into `<string>` as is). So it is registered
//! only for an app in an 「アプリケーション」 folder, whose path cannot
//! break the XML.

use std::path::{Component, Path};

/// Why the login item is not registered for this executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationProblem {
    /// Not inside a `.app` under /Applications or ~/Applications.
    NotInApplications,
    /// `&`, `<`, `>`, a control character, or a name that is not UTF-8.
    UnsafeCharacters,
}

impl LocationProblem {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotInApplications => {
                "ログイン時に起動するには、nogoji.app を「アプリケーション」フォルダに置いてください。"
            }
            Self::UnsafeCharacters => {
                "nogoji.app のあるフォルダの名前に & < > などの使えない文字が入っているため、ログイン時に起動できません。"
            }
        }
    }
}

/// `exe` is the canonical path of the running executable (the plugin
/// writes the same path), `home` the user's home folder.
pub fn location_check(exe: &Path, home: &Path) -> Result<(), LocationProblem> {
    if !in_applications(exe, home) {
        return Err(LocationProblem::NotInApplications);
    }
    match exe.to_str() {
        Some(path) if !path.chars().any(unsafe_char) => Ok(()),
        _ => Err(LocationProblem::UnsafeCharacters),
    }
}

/// Would break the plist's XML, or cannot be written in it.
fn unsafe_char(c: char) -> bool {
    matches!(c, '&' | '<' | '>') || c.is_control()
}

/// Absolute, without `.` or `..`, and inside a `.app` folder under
/// /Applications or ~/Applications.
fn in_applications(exe: &Path, home: &Path) -> bool {
    let plain = exe
        .components()
        .all(|part| matches!(part, Component::RootDir | Component::Normal(_)));
    if !exe.is_absolute() || !plain {
        return false;
    }
    let roots = [
        Path::new("/Applications").to_path_buf(),
        home.join("Applications"),
    ];
    roots
        .iter()
        .filter_map(|root| exe.strip_prefix(root).ok())
        .any(inside_app_bundle)
}

/// Some folder of `rest` (not its last part) is named `*.app`.
fn inside_app_bundle(rest: &Path) -> bool {
    let parts: Vec<Component> = rest.components().collect();
    parts.split_last().is_some_and(|(_, folders)| {
        folders
            .iter()
            .any(|folder| folder.as_os_str().as_encoded_bytes().ends_with(b".app"))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const HOME: &str = "/Users/someone";

    fn check_str(exe: &str) -> Result<(), LocationProblem> {
        location_check(&PathBuf::from(exe), Path::new(HOME))
    }

    #[test]
    fn an_app_in_either_applications_folder_is_accepted() {
        for exe in [
            "/Applications/nogoji.app/Contents/MacOS/nogoji",
            "/Users/someone/Applications/nogoji.app/Contents/MacOS/nogoji",
            "/Applications/Tools/nogoji.app/Contents/MacOS/nogoji",
        ] {
            assert_eq!(check_str(exe), Ok(()), "{exe}");
        }
    }

    #[test]
    fn anywhere_else_is_refused() {
        for exe in [
            "/Users/someone/Downloads/nogoji.app/Contents/MacOS/nogoji",
            "/private/tmp/nogoji.app/Contents/MacOS/nogoji",
            "/Volumes/nogoji/nogoji.app/Contents/MacOS/nogoji",
            // Not inside a .app.
            "/Applications/nogoji",
            "/Applications/tools/nogoji",
            // Someone else's Applications folder.
            "/Users/other/Applications/nogoji.app/Contents/MacOS/nogoji",
            // `..` would leave the folder.
            "/Applications/../private/tmp/x.app/Contents/MacOS/nogoji",
            "/Applicationsfoo/nogoji.app/Contents/MacOS/nogoji",
            "Applications/nogoji.app/Contents/MacOS/nogoji",
        ] {
            assert_eq!(
                check_str(exe),
                Err(LocationProblem::NotInApplications),
                "{exe}"
            );
        }
    }

    #[test]
    fn the_app_folder_itself_is_not_the_executable() {
        assert_eq!(
            check_str("/Applications/nogoji.app"),
            Err(LocationProblem::NotInApplications)
        );
    }

    #[test]
    fn xml_special_characters_are_refused() {
        for exe in [
            "/Applications/A&B/nogoji.app/Contents/MacOS/nogoji",
            "/Applications/<x>/nogoji.app/Contents/MacOS/nogoji",
            "/Users/someone/Applications/a>b.app/Contents/MacOS/nogoji",
        ] {
            assert_eq!(
                check_str(exe),
                Err(LocationProblem::UnsafeCharacters),
                "{exe}"
            );
        }
    }

    #[test]
    fn control_characters_are_refused() {
        for exe in [
            "/Applications/a\nb/nogoji.app/Contents/MacOS/nogoji",
            "/Applications/nogoji\t.app/Contents/MacOS/nogoji",
            "/Users/someone/Applications/x\u{7f}/nogoji.app/Contents/MacOS/nogoji",
            "/Applications/x\u{85}y/nogoji.app/Contents/MacOS/nogoji",
        ] {
            assert_eq!(
                check_str(exe),
                Err(LocationProblem::UnsafeCharacters),
                "{exe:?}"
            );
        }
    }

    #[test]
    fn a_path_that_is_not_utf8_is_refused() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let mut exe = PathBuf::from("/Applications");
        exe.push(OsStr::from_bytes(b"n\xffgoji.app"));
        exe.push("Contents/MacOS/nogoji");
        assert_eq!(
            location_check(&exe, Path::new(HOME)),
            Err(LocationProblem::UnsafeCharacters)
        );
    }

    #[test]
    fn each_problem_has_a_message() {
        assert!(LocationProblem::NotInApplications
            .message()
            .contains("「アプリケーション」フォルダ"));
        assert!(LocationProblem::UnsafeCharacters
            .message()
            .contains("& < >"));
    }
}
