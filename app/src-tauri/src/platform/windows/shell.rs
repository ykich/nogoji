//! Handing things to Windows' own apps: showing a file or a folder in
//! Explorer. The Shell is called in-process (no `explorer.exe` command
//! line: it exits with 1 even on success and splits paths at commas), so
//! every failure is an OS error ([`ShellError::Failed`]). Each call can
//! take a moment while Explorer starts; call it off the main thread.

use std::io;
use std::mem::size_of;
use std::path::Path;

use windows::core::{w, HSTRING};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteExW, SEE_MASK_CLASSNAME,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::com::ComApartment;
use super::without_verbatim_disk;
use crate::platform::{RevealAs, ShellError};

/// Shows `path` in Explorer: selected in its folder, or the folder itself
/// opened (refused for anything that is not a folder).
pub fn reveal(path: &Path, how: RevealAs) -> Result<(), ShellError> {
    let _apartment = ComApartment::single_threaded();
    match how {
        RevealAs::Selected => select_in_folder(path),
        RevealAs::Folder => open_folder(path),
    }
    .map_err(ShellError::Failed)
}

/// Windows has no screen for nogoji to be allowed to send keys, and the
/// settings never offer it there: refused, nothing is opened.
pub fn open_permission_settings() -> Result<(), ShellError> {
    Err(ShellError::Failed(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows has no permission screen for sending keys",
    )))
}

/// Opens the folder of `path` with `path` selected.
fn select_in_folder(path: &Path) -> io::Result<()> {
    let path = without_verbatim_disk(path);
    // SAFETY: the path is a NUL-terminated string alive for the call; the
    // item list is freed below, after its only use.
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
        if item.is_null() {
            // The call sets no last error.
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the Shell does not know this path",
            ));
        }
        // A full item list and no children: its folder, with it selected.
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        result.map_err(os_error)
    }
}

/// The Win32 code inside an HRESULT of the Win32 facility (0x8007xxxx),
/// so `kind()` reads it (`NotFound`, ...); windows-result 0.4 would keep
/// the whole HRESULT. Any other HRESULT is kept as it is.
fn os_error(error: windows::core::Error) -> io::Error {
    const WIN32_FACILITY: u32 = 0x8007_0000;
    let code = error.code().0 as u32;
    if code & 0xFFFF_0000 == WIN32_FACILITY {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::from(error)
    }
}

/// Opens the folder `path` itself in Explorer.
fn open_folder(path: &Path) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "only a folder is opened",
        ));
    }
    let file = HSTRING::from(without_verbatim_disk(path).as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Wait for the Shell to hand it over (this thread may end soon
        // after); errors come back without a dialog. The class makes the
        // Shell treat the path as a folder whatever its name looks like.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_CLASSNAME,
        lpVerb: w!("explore"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpClass: w!("Folder"),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points at live for the call.
    unsafe { ShellExecuteExW(&raw mut info) }.map_err(os_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HRESULT;

    #[test]
    fn a_win32_error_inside_an_hresult_keeps_its_kind() {
        let not_found = os_error(HRESULT(0x8007_0002_u32 as i32).into());
        assert_eq!(not_found.kind(), io::ErrorKind::NotFound);
        assert_eq!(not_found.raw_os_error(), Some(2));
        let other = os_error(HRESULT(0x8000_4005_u32 as i32).into());
        assert_eq!(other.raw_os_error(), Some(0x8000_4005_u32 as i32));
    }

    #[test]
    fn the_permission_screen_is_never_opened() {
        let Err(ShellError::Failed(error)) = open_permission_settings() else {
            panic!("must be refused");
        };
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn a_file_is_never_opened_as_a_folder() {
        let file = std::env::current_exe().expect("test binary");
        let Err(ShellError::Failed(error)) = reveal(&file, RevealAs::Folder) else {
            panic!("a file must be refused");
        };
        assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    }
}
