use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use super::{handle, PrivateDescriptor, Security, UserSid};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, WRITE_DAC,
};

/// `ERROR_PRIVILEGE_NOT_HELD`: creating a symlink needs Developer Mode
/// or an elevated process.
const PRIVILEGE_NOT_HELD: i32 = 1314;

fn open_security(path: &Path, access: u32) -> std::fs::File {
    OpenOptions::new()
        .access_mode(access)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .expect("open for its security information")
}

/// The SIDs besides the user, SYSTEM and Administrators that may use
/// `path` at all (a link there is looked at itself). Empty when the
/// user owns it and nobody else may use it.
pub fn others(path: &Path) -> Vec<String> {
    let file = open_security(path, (READ_CONTROL | FILE_READ_ATTRIBUTES).0);
    let security = Security::of(&file).expect("security info");
    let user = UserSid::current().expect("user");
    let mut others = security.others(user, u32::MAX).expect("DACL");
    if !security.owned_by(user) {
        others.push("(owner is not the user)".to_string());
    }
    if !security.is_protected().expect("control bits") {
        others.push("(DACL not protected)".to_string());
    }
    others
}

/// True when only the user, SYSTEM and Administrators may use `path`.
pub fn owner_only(path: &Path) -> bool {
    others(path).is_empty()
}

/// Gives Users (`S-1-5-32-545`) read access
/// and Authenticated Users (`S-1-5-11`) write access to `path`, like a
/// file made by hand under `C:\`.
pub fn open_to_others(path: &Path) {
    set_dacl(
        path,
        "(A;{i};FA;;;{me})(A;{i};0x1200a9;;;BU)(A;{i};0x1301bf;;;AU)",
    );
}

/// The user has full access and Users may only read (like mode 755).
pub fn readable_by_others(path: &Path) {
    set_dacl(path, "(A;{i};FA;;;{me})(A;{i};0x1200a9;;;BU)");
}

/// Nobody may open `path`, not even the user. Undo it with [`unlock`]:
/// `CreateFileW` always asks for `SYNCHRONIZE | FILE_READ_ATTRIBUTES`,
/// which the owner no longer has, so only a by-name call can.
pub fn lock(path: &Path) {
    set_dacl(path, "");
}

/// Gives the user full access to a [`lock`]ed path again (icacls sets
/// the DACL by name).
pub fn unlock(path: &Path) {
    let user = UserSid::current().expect("user").string().expect("SID");
    let status = std::process::Command::new("icacls")
        .arg(path)
        .arg("/grant")
        .arg(format!(
            "*{user}:{}F",
            if super::is_existing_dir(path) {
                "(OI)(CI)"
            } else {
                ""
            }
        ))
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run icacls");
    assert!(status.success(), "icacls /grant failed");
}

/// Sets a protected DACL made of `aces` (SDDL), where `{me}` is the
/// user's SID and `{i}` the inheritance flags for a folder.
fn set_dacl(path: &Path, aces: &str) {
    let user = UserSid::current().expect("user").string().expect("SID");
    let inherit = if super::is_existing_dir(path) {
        "OICI"
    } else {
        ""
    };
    let aces = aces.replace("{me}", &user).replace("{i}", inherit);
    let descriptor = PrivateDescriptor::from_sddl(&format!("D:P{aces}")).expect("SDDL");
    let file = open_security(path, (READ_CONTROL | WRITE_DAC).0);
    descriptor.apply(handle(&file)).expect("set DACL");
}

/// Makes a junction (no privilege needed) at `link` to the folder
/// `target`.
pub fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run mklink");
    assert!(status.success(), "mklink /J failed");
}

/// Makes a file symlink, or returns false when this process may not
/// (Developer Mode off and not elevated): the caller skips that part.
pub fn symlink_file(link: &Path, target: &Path) -> bool {
    match std::os::windows::fs::symlink_file(target, link) {
        Ok(()) => true,
        Err(error) if error.raw_os_error() == Some(PRIVILEGE_NOT_HELD) => {
            eprintln!("skipped: creating a symlink needs Developer Mode");
            false
        }
        Err(error) => panic!("symlink_file: {error}"),
    }
}
