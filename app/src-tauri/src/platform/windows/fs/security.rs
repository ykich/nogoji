//! Owners, DACLs and SIDs for the owner-only rules in `fs`, and the error
//! conversion every Win32 call there goes through.

use std::ffi::c_void;
use std::fs::File;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, Prefix};
use std::sync::OnceLock;

use windows::core::{BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    AclSizeInformation, CopySid, EqualSid, GetAce, GetAclInformation, GetLengthSid,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation, IsWellKnownSid,
    SetKernelObjectSecurity, TokenUser, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid,
    WinCreatorOwnerSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// ACE types that only take rights away (access-denied: plain, object and
/// callback forms): they can never make a file less private.
const DENY_ACE_TYPES: [u8; 4] = [1, 6, 10, 12];
/// `ACCESS_ALLOWED_ACE_TYPE`, and `ACCESS_ALLOWED_CALLBACK_ACE_TYPE` (a
/// conditional entry, as app packages put on Program Files folders): both
/// start with the header, the mask and the SID, the second followed by
/// its condition, which is not read; the entry is taken as granting its
/// mask whatever the condition says, which can only refuse more.
const ALLOW_ACE_TYPES: [u8; 2] = [0, 9];
/// `INHERIT_ONLY_ACE`: the entry is only handed down to what is made
/// inside; it does not apply to the folder itself.
const INHERIT_ONLY_FLAG: u8 = 0x08;
/// `NT SERVICE\TrustedInstaller`, the owner of `C:\` and of Windows' own
/// files (it has no `WELL_KNOWN_SID_TYPE`).
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// `HRESULT_FROM_WIN32`: facility 7 with the failure bit.
const WIN32_HRESULT_PREFIX: u32 = 0x8007_0000;
const WIN32_HRESULT_MASK: u32 = 0xFFFF_0000;
const WIN32_CODE_MASK: u32 = 0x0000_FFFF;

/// Keeps the Win32 error code, so `ErrorKind` (NotFound, AlreadyExists,
/// PermissionDenied, …) means what it means for std's own calls.
pub(super) fn io_error(error: windows::core::Error) -> std::io::Error {
    let code = error.code().0 as u32;
    if code & WIN32_HRESULT_MASK == WIN32_HRESULT_PREFIX {
        std::io::Error::from_raw_os_error((code & WIN32_CODE_MASK) as i32)
    } else {
        std::io::Error::other(error)
    }
}

/// `.io()` on a `windows` result: see [`io_error`].
pub(super) trait Win32Io<T> {
    fn io(self) -> std::io::Result<T>;
}

impl<T> Win32Io<T> for windows::core::Result<T> {
    fn io(self) -> std::io::Result<T> {
        self.map_err(io_error)
    }
}

pub(super) fn win32(status: WIN32_ERROR) -> std::io::Result<()> {
    if status.is_ok() {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(status.0 as i32))
    }
}

pub(super) fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

/// A path for a direct Win32 call, as std passes it: refused if it holds a
/// NUL (Win32 would cut it there), and made absolute with the `\\?\` prefix
/// so a path longer than `MAX_PATH` works.
pub(super) fn wide_path(path: &Path) -> std::io::Result<HSTRING> {
    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains a NUL character",
        ));
    }
    let absolute = std::path::absolute(path)?;
    // UTF-16 units throughout, so a name that is not valid Unicode stays
    // the same name.
    let units: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    let prefix = match absolute.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.kind()),
        _ => None,
    };
    let wide = match prefix {
        // Already verbatim (or a device): `/` is a plain character there.
        Some(
            Prefix::Verbatim(_)
            | Prefix::VerbatimUNC(..)
            | Prefix::VerbatimDisk(_)
            | Prefix::DeviceNS(_),
        ) => units,
        // `\\server\share\…` becomes `\\?\UNC\server\share\…`.
        Some(Prefix::UNC(..)) => [wide(r"\\?\UNC\"), backslashes(&units[2..])].concat(),
        Some(Prefix::Disk(_)) => [wide(r"\\?\"), backslashes(&units)].concat(),
        None => backslashes(&units),
    };
    Ok(HSTRING::from_wide(&wide))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A verbatim path takes only `\` as a separator.
fn backslashes(units: &[u16]) -> Vec<u16> {
    let (slash, backslash) = (u16::from(b'/'), u16::from(b'\\'));
    units
        .iter()
        .map(|&unit| if unit == slash { backslash } else { unit })
        .collect()
}

/// The current user's SID, copied out of the process token once (into
/// `u32`s, so it is aligned as a SID must be).
pub(super) struct UserSid(Vec<u32>);

impl UserSid {
    pub(super) fn current() -> std::io::Result<&'static Self> {
        static USER: OnceLock<UserSid> = OnceLock::new();
        if let Some(user) = USER.get() {
            return Ok(user);
        }
        let user = Self::from_process()?;
        Ok(USER.get_or_init(|| user))
    }

    fn from_process() -> std::io::Result<Self> {
        // SAFETY: the pseudo handle is always valid and needs no closing.
        Self::of_process(unsafe { GetCurrentProcess() })
    }

    /// The user `process` runs as (the handle needs
    /// `PROCESS_QUERY_LIMITED_INFORMATION`).
    pub(super) fn of_process(process: HANDLE) -> std::io::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: `process` is an open process handle; `token` is writable
        // and closed below.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token).io()? };
        let copied = Self::from_token(token);
        // SAFETY: `token` came from OpenProcessToken and is closed only here.
        unsafe { CloseHandle(token).io()? };
        copied
    }

    fn from_token(token: HANDLE) -> std::io::Result<Self> {
        let mut len = 0u32;
        // SAFETY: a size query; it fails with "insufficient buffer" and
        // sets `len`.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &raw mut len) };
        // u64 so the TOKEN_USER read below is aligned.
        let mut buffer = vec![0u64; (len as usize).div_ceil(size_of::<u64>())];
        // SAFETY: `buffer` is writable for at least `len` bytes.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast::<c_void>()),
                len,
                &raw mut len,
            )
            .io()?;
        }
        // SAFETY: the call filled the buffer with a TOKEN_USER, whose SID
        // points into the same buffer and is valid while it lives.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        copy_sid(sid).map(Self)
    }

    pub(super) fn same_as(&self, other: &Self) -> bool {
        // SAFETY: both SIDs are valid while `self` and `other` live.
        unsafe { EqualSid(self.psid(), other.psid()) }.is_ok()
    }

    fn psid(&self) -> PSID {
        PSID(self.0.as_ptr().cast_mut().cast::<c_void>())
    }

    pub(super) fn string(&self) -> std::io::Result<String> {
        sid_string(self.psid())
    }
}

/// Copies a valid SID into an owned, aligned buffer.
fn copy_sid(sid: PSID) -> std::io::Result<Vec<u32>> {
    // SAFETY: `sid` is a valid SID; its length is read from its own header.
    let len = unsafe { GetLengthSid(sid) };
    let mut buffer = vec![0u32; (len as usize).div_ceil(size_of::<u32>())];
    // SAFETY: `buffer` is writable for at least `len` bytes and `sid` is
    // valid.
    unsafe { CopySid(len, PSID(buffer.as_mut_ptr().cast::<c_void>()), sid).io()? };
    Ok(buffer)
}

fn sid_string(sid: PSID) -> std::io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` is valid; the string is freed below with LocalFree.
    unsafe {
        ConvertSidToStringSidW(sid, &raw mut text).io()?;
        let owned = text.to_string();
        let _ = LocalFree(Some(HLOCAL(text.0.cast::<c_void>())));
        owned.map_err(|_| std::io::Error::other("SID string is not UTF-16"))
    }
}

/// Owner and DACL of an open file or folder, read through its handle (it
/// must be open with READ_CONTROL).
pub(super) struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
    owner: PSID,
    dacl: *mut ACL,
}

impl Security {
    pub(super) fn of(file: &File) -> std::io::Result<Self> {
        let mut security = Self {
            descriptor: PSECURITY_DESCRIPTOR::default(),
            owner: PSID::default(),
            dacl: std::ptr::null_mut(),
        };
        // SAFETY: the handle is open with READ_CONTROL; the out pointers are
        // writable and point into the descriptor, freed in Drop.
        let status = unsafe {
            GetSecurityInfo(
                handle(file),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&raw mut security.owner),
                None,
                Some(&raw mut security.dacl),
                None,
                Some(&raw mut security.descriptor),
            )
        };
        win32(status)?;
        Ok(security)
    }

    pub(super) fn owned_by(&self, user: &UserSid) -> bool {
        // SAFETY: both SIDs are valid while `self` and `user` live.
        !self.owner.is_invalid() && unsafe { EqualSid(self.owner, user.psid()) }.is_ok()
    }

    /// The owner is the user, SYSTEM, Administrators or TrustedInstaller
    /// (an owner may always change the DACL).
    pub(super) fn owner_is_trusted(&self, user: &UserSid) -> bool {
        if self.owner.is_invalid() {
            return false;
        }
        // SAFETY: both SIDs are valid while `self` and `user` live.
        let known = unsafe {
            EqualSid(self.owner, user.psid()).is_ok()
                || [WinLocalSystemSid, WinBuiltinAdministratorsSid]
                    .into_iter()
                    .any(|known| IsWellKnownSid(self.owner, known).as_bool())
        };
        known || is_trusted_installer(self.owner)
    }

    /// True when the DACL takes nothing from the parent folder, so a later
    /// change there cannot reach this file.
    pub(super) fn is_protected(&self) -> std::io::Result<bool> {
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: the descriptor is valid while `self` lives; the out
        // pointers are writable.
        unsafe {
            GetSecurityDescriptorControl(self.descriptor, &raw mut control, &raw mut revision)
                .io()?;
        }
        Ok(control & SE_DACL_PROTECTED.0 != 0)
    }

    /// SIDs besides the trusted ones (see [`is_trusted`]) that an allow
    /// entry grants any of `rights`. Inherit-only entries count too: they
    /// say what files made inside later will allow. A missing DACL grants
    /// everyone everything; an allow entry of a kind this does not read
    /// counts as someone else.
    pub(super) fn others(&self, user: &UserSid, rights: u32) -> std::io::Result<Vec<String>> {
        self.allowed_others(user, rights, true)
    }

    /// Like [`Self::others`], but only the entries that apply to this file
    /// or folder itself: inherit-only entries are left out.
    pub(super) fn others_here(&self, user: &UserSid, rights: u32) -> std::io::Result<Vec<String>> {
        self.allowed_others(user, rights, false)
    }

    fn allowed_others(
        &self,
        user: &UserSid,
        rights: u32,
        inherit_only_counts: bool,
    ) -> std::io::Result<Vec<String>> {
        if self.dacl.is_null() {
            return Ok(vec!["everyone (no DACL)".to_string()]);
        }
        let mut size = ACL_SIZE_INFORMATION::default();
        // SAFETY: the DACL is valid while `self` lives; `size` is writable.
        unsafe {
            GetAclInformation(
                self.dacl,
                (&raw mut size).cast::<c_void>(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
            .io()?;
        }
        let mut others = Vec::new();
        for index in 0..size.AceCount {
            let mut ace = std::ptr::null_mut();
            // SAFETY: `index` is below the ACE count; the ACE points into
            // the DACL, valid while `self` lives.
            unsafe { GetAce(self.dacl, index, &raw mut ace).io()? };
            if let Some(other) = other_in(ace, user, rights, inherit_only_counts)? {
                if !others.contains(&other) {
                    others.push(other);
                }
            }
        }
        Ok(others)
    }
}

/// The someone else one ACE lets use the file, if any.
fn other_in(
    ace: *mut c_void,
    user: &UserSid,
    rights: u32,
    inherit_only_counts: bool,
) -> std::io::Result<Option<String>> {
    // SAFETY: every ACE starts with an ACE_HEADER.
    let header = unsafe { *ace.cast::<ACE_HEADER>() };
    if !inherit_only_counts && header.AceFlags & INHERIT_ONLY_FLAG != 0 {
        return Ok(None);
    }
    if DENY_ACE_TYPES.contains(&header.AceType) {
        return Ok(None);
    }
    if !ALLOW_ACE_TYPES.contains(&header.AceType) {
        return Ok(Some(format!("an ACE of type {}", header.AceType)));
    }
    // SAFETY: both allow types begin as an ACCESS_ALLOWED_ACE (header,
    // mask, then the SID at `SidStart`).
    let (mask, sid) = unsafe {
        let allow = ace.cast::<ACCESS_ALLOWED_ACE>();
        (
            (*allow).Mask,
            PSID((&raw mut (*allow).SidStart).cast::<c_void>()),
        )
    };
    if mask & rights == 0 || is_trusted(sid, user) {
        return Ok(None);
    }
    sid_string(sid).map(Some)
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from GetSecurityInfo and is freed once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.descriptor.0))) };
    }
}

/// The user, SYSTEM, Administrators, TrustedInstaller, CREATOR OWNER and
/// OWNER RIGHTS. TrustedInstaller is the Windows component that owns
/// Program Files and has full control of every folder in it; it stands
/// above Administrators. The last two stand for the owner, which callers
/// check is the user or (with [`Security::owner_is_trusted`]) another
/// trusted account.
fn is_trusted(sid: PSID, user: &UserSid) -> bool {
    // SAFETY: both SIDs are valid for the duration of the calls.
    let known = unsafe {
        EqualSid(sid, user.psid()).is_ok()
            || [
                WinLocalSystemSid,
                WinBuiltinAdministratorsSid,
                WinCreatorOwnerSid,
                WinCreatorOwnerRightsSid,
            ]
            .into_iter()
            .any(|known| IsWellKnownSid(sid, known).as_bool())
    };
    known || is_trusted_installer(sid)
}

fn is_trusted_installer(sid: PSID) -> bool {
    sid_string(sid).is_ok_and(|sid| sid == TRUSTED_INSTALLER)
}

/// Whether the owner-only DACL is passed on to what is created inside.
#[derive(Clone, Copy)]
pub(super) enum Inherit {
    /// A folder: files and folders made inside get the same entries.
    ToChildren,
    /// A file.
    No,
}

/// A self-relative security descriptor: owner = the user, and a protected
/// DACL allowing only the user, SYSTEM and Administrators.
pub(super) struct PrivateDescriptor(PSECURITY_DESCRIPTOR);

impl PrivateDescriptor {
    pub(super) fn new(inherit: Inherit) -> std::io::Result<Self> {
        let user = UserSid::current()?.string()?;
        let flags = match inherit {
            Inherit::ToChildren => "OICI",
            Inherit::No => "",
        };
        Self::from_sddl(&format!(
            "O:{user}D:P(A;{flags};FA;;;{user})(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)"
        ))
    }

    /// Any descriptor written in SDDL (the tests use it to open files up).
    pub(super) fn from_sddl(sddl: &str) -> std::io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the string outlives the call; the descriptor is freed in
        // Drop.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
            .io()?;
        }
        Ok(Self(descriptor))
    }

    /// For `CreateFileW` / `CreateDirectoryW`; valid while `self` lives.
    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }

    /// Sets this DACL on the one object behind `target` (open with
    /// WRITE_DAC). `SetKernelObjectSecurity` passes nothing down to a
    /// folder's contents, unlike `SetSecurityInfo`. The descriptor's own
    /// "protected" bit (SDDL `D:P`) says whether the object still takes
    /// entries from its folder. A descriptor without a DACL is refused: it
    /// would mean "everyone may do anything".
    pub(super) fn apply(&self, target: HANDLE) -> std::io::Result<()> {
        let mut present = BOOL::default();
        let mut defaulted = BOOL::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: the descriptor is valid while `self` lives; the out
        // pointers are writable.
        unsafe {
            GetSecurityDescriptorDacl(self.0, &raw mut present, &raw mut dacl, &raw mut defaulted)
                .io()?;
        }
        if !present.as_bool() || dacl.is_null() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "security descriptor has no DACL",
            ));
        }
        // SAFETY: `target` is open with WRITE_DAC and the descriptor is
        // valid for the call.
        unsafe { SetKernelObjectSecurity(target, DACL_SECURITY_INFORMATION, self.0).io() }
    }
}

impl Drop for PrivateDescriptor {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from the SDDL conversion and is freed
        // once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}
