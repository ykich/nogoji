use std::fs::OpenOptions;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use super::{handle, PrivateDescriptor, Security, UserSid};
use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Storage::FileSystem::{
    GetCompressedFileSizeW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    WRITE_DAC,
};
use windows::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
use windows::Win32::System::IO::DeviceIoControl;

/// `ERROR_PRIVILEGE_NOT_HELD`: creating a symlink needs Developer Mode
/// or an elevated process.
const PRIVILEGE_NOT_HELD: i32 = 1314;
/// `IO_REPARSE_TAG_MOUNT_POINT` (a junction), in
/// `Win32_System_SystemServices`, a feature not otherwise needed.
const MOUNT_POINT_TAG: u32 = 0xA000_0003;
/// `REPARSE_DATA_BUFFER` header: tag, data length, reserved.
const REPARSE_HEADER_LEN: usize = 8;
/// The mount-point part before the names: four `u16` offsets and lengths.
const MOUNT_POINT_FIELDS_LEN: usize = 8;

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

/// The user has full access, and a conditional entry (type 9, as app
/// packages add) gives Authenticated Users `rights` (an SDDL mask such as
/// `0x1200a9`, read, or `0x1301bf`, modify).
pub fn conditional_for_others(path: &Path, rights: &str) {
    set_dacl(
        path,
        &format!("(A;{{i}};FA;;;{{me}})(XA;;{rights};;;AU;(Exists WIN://SYSAPPID))"),
    );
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
/// `target`: an empty folder given a mount-point reparse point with
/// `FSCTL_SET_REPARSE_POINT`, as `mklink /J` does, without a shell.
pub fn junction(link: &Path, target: &Path) {
    let buffer = mount_point_buffer(target);
    std::fs::create_dir(link).expect("folder for the junction");
    let folder = OpenOptions::new()
        .access_mode(GENERIC_WRITE.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(link)
        .expect("open the junction folder");
    let mut returned = 0u32;
    // SAFETY: the buffer is a complete REPARSE_DATA_BUFFER that outlives
    // the call; the handle is open for writing.
    unsafe {
        DeviceIoControl(
            handle(&folder),
            FSCTL_SET_REPARSE_POINT,
            Some(buffer.as_ptr().cast()),
            buffer.len() as u32,
            None,
            0,
            Some(&raw mut returned),
            None,
        )
    }
    .expect("FSCTL_SET_REPARSE_POINT");
}

/// A mount-point `REPARSE_DATA_BUFFER` naming `target`: the NT name
/// (`\??\C:\...`) and the name shown to people, each NUL-terminated.
fn mount_point_buffer(target: &Path) -> Vec<u8> {
    let target = std::path::absolute(target).expect("absolute target");
    let shown: Vec<u16> = target.as_os_str().encode_wide().collect();
    let nt: Vec<u16> = r"\??\"
        .encode_utf16()
        .chain(shown.iter().copied())
        .collect();
    let nt_len = u16::try_from(nt.len() * 2).expect("short path");
    let shown_len = u16::try_from(shown.len() * 2).expect("short path");
    let names: Vec<u16> = [&nt[..], &[0], &shown[..], &[0]].concat();
    let data_len = u16::try_from(MOUNT_POINT_FIELDS_LEN + names.len() * 2).expect("short path");
    let mut buffer = Vec::with_capacity(REPARSE_HEADER_LEN + usize::from(data_len));
    buffer.extend(MOUNT_POINT_TAG.to_le_bytes());
    buffer.extend(data_len.to_le_bytes());
    buffer.extend(0u16.to_le_bytes());
    for field in [0, nt_len, nt_len + 2, shown_len] {
        buffer.extend(field.to_le_bytes());
    }
    buffer.extend(names.iter().flat_map(|unit| unit.to_le_bytes()));
    buffer
}

/// WOF-compresses `path` (`compact /c /exe:xpress4k`, no admin needed),
/// which leaves a reparse point (tag `IO_REPARSE_TAG_WOF`) that is not a
/// link, and checks that it took: less space on disk than the file's size.
/// Needs an NTFS %TEMP% (WOF does not work on ReFS or a Dev Drive) and a
/// file of several KB of repetitive text; the tests give it that, and
/// fail rather than skip if it does not compress.
pub fn wof_compress(path: &Path) {
    let status = std::process::Command::new("compact")
        .args(["/c", "/exe:xpress4k"])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run compact");
    assert!(status.success(), "compact /exe failed");
    let size = std::fs::metadata(path).expect("metadata").len();
    let mut high = 0u32;
    // SAFETY: the path string outlives the call and `high` is writable.
    let low =
        unsafe { GetCompressedFileSizeW(&HSTRING::from(path.as_os_str()), Some(&raw mut high)) };
    // INVALID_FILE_SIZE with an error set means the call failed.
    let error = std::io::Error::last_os_error();
    assert!(
        low != u32::MAX || error.raw_os_error() == Some(0),
        "GetCompressedFileSizeW: {error}"
    );
    let on_disk = (u64::from(high) << 32) | u64::from(low);
    assert!(on_disk < size, "not compressed: {on_disk} of {size} bytes");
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
