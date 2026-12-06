//! The sign-in item's registry values, in HKCU only: the Run value nogoji
//! writes, and the entry Task Manager keeps when the user turns an item
//! off there (`StartupApproved`). HKLM is never read or written. HKCU is
//! the hive of the account nogoji runs as: the signed-in user's, also when
//! elevated with that user's own (split) token, but another account's
//! when started as administrator with that account's password; the
//! location check (`autostart`) refuses that case before anything is
//! written.
//!
//! The decisions are in [`SignInItem`] over the [`UserValues`] trait, so
//! they are tested with a fake; [`Hkcu`] is the real registry.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
};

/// The name of the Run value (no existing Windows users: no migration).
pub const RUN_VALUE_NAME: &str = "nogoji";

/// Where Windows looks for programs to start at sign-in.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Where Task Manager notes the items the user let start or stopped.
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// What Task Manager writes for an item it lets start; written with the
/// Run value so an earlier 「無効」 there does not silently win.
const APPROVED_ENABLED: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// The bit of the mark's first byte that Task Manager sets for a stopped
/// item (01, 03, 07).
const STOPPED_BIT: u8 = 0x01;

/// How often a value that grows between the size query and the read is
/// asked for again.
const READ_TRIES: usize = 3;

/// A registry value as stored: its type and its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub kind: REG_VALUE_TYPE,
    pub data: Vec<u8>,
}

/// The HKCU values the item needs. Errors are the OS's own words.
pub trait UserValues {
    /// The value as stored (a `REG_EXPAND_SZ` is not expanded); `Ok(None)`
    /// when the value or its key is missing.
    fn read(&self, key: &str, name: &str) -> Result<Option<Value>, String>;
    /// Writes a string value, creating the key if it is missing.
    fn write_string(&self, key: &str, name: &str, text: &str) -> Result<(), String>;
    /// Writes a binary value; `Ok(false)` and nothing written when the key
    /// is missing.
    fn write_bytes_if_key_exists(
        &self,
        key: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<bool, String>;
    /// Deletes a value; `Ok` when it or its key is already missing.
    fn delete(&self, key: &str, name: &str) -> Result<(), String>;
}

/// The sign-in item: the Run value, and Task Manager's say on it.
pub struct SignInItem<V = Hkcu> {
    values: V,
}

impl SignInItem<Hkcu> {
    pub fn new() -> Self {
        Self { values: Hkcu }
    }
}

impl<V: UserValues> SignInItem<V> {
    /// On: the Run value exists (whatever it holds) and Task Manager has
    /// not stopped it.
    pub fn is_enabled(&self) -> Result<bool, String> {
        if self.values.read(RUN_KEY, RUN_VALUE_NAME)?.is_none() {
            return Ok(false);
        }
        let approval = self.values.read(APPROVED_KEY, RUN_VALUE_NAME)?;
        Ok(approved(approval.as_ref().map(|mark| mark.data.as_slice())))
    }

    /// Marks the item allowed in Task Manager, when Task Manager keeps such
    /// marks, then writes `command` (the quoted path, nothing else). In
    /// that order, so a failure leaves no Run value that an old stop still
    /// holds back: a mark without the value means nothing.
    pub fn enable(&self, command: &str) -> Result<(), String> {
        self.values
            .write_bytes_if_key_exists(APPROVED_KEY, RUN_VALUE_NAME, &APPROVED_ENABLED)?;
        self.values.write_string(RUN_KEY, RUN_VALUE_NAME, command)
    }

    /// Deletes the Run value. Task Manager's mark is left: it means
    /// nothing without the value, and is overwritten by the next enable.
    pub fn disable(&self) -> Result<(), String> {
        self.values.delete(RUN_KEY, RUN_VALUE_NAME)
    }

    /// The Run value is a `REG_SZ` holding `command` (a quoted path, as
    /// [`Self::enable`] writes it), stopped in Task Manager or not. Letter
    /// case is ignored as Windows ignores it in paths
    /// ([`same_ignoring_case`]); anything more (an argument) or less (no
    /// quotes) is another command. So a value written by hand in another
    /// form or of another type reads as another copy's, and the startup
    /// refresh keeps it: nogoji only ever writes this form.
    pub fn holds(&self, command: &str) -> Result<bool, String> {
        let Some(value) = self.values.read(RUN_KEY, RUN_VALUE_NAME)? else {
            return Ok(false);
        };
        Ok(value.kind == REG_SZ
            && string_data(&value.data).is_some_and(|held| same_ignoring_case(&held, command)))
    }
}

/// The same text ignoring letter case as the file system does
/// (`CompareStringOrdinal`, Windows' own case table): unlike
/// `to_lowercase`, the Kelvin sign (U+212A) is not a `k`.
fn same_ignoring_case(a: &str, b: &str) -> bool {
    let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
    // A Run value is far shorter than the i32 length the call takes.
    if i32::try_from(a.len()).is_err() || i32::try_from(b.len()).is_err() {
        return false;
    }
    // SAFETY: two slices alive for the call, their lengths checked above.
    unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
}

/// Task Manager lets the item start. Its mark is a state byte, three zero
/// bytes, and the time the item was stopped. The state's lowest bit alone
/// decides: on a Windows 11 PC (2026-12-05) Task Manager showed 02 (zero
/// time) as on and 01 and 03 as off, 01 with a zero time as well, which
/// auto-launch 0.6.0's time rule (`last_eight_bytes_all_zeros`) reads as
/// on. The time is not used: 02 or 06 with a time was not seen. No mark,
/// or an empty one, is on.
fn approved(mark: Option<&[u8]>) -> bool {
    !mark
        .and_then(<[u8]>::first)
        .is_some_and(|state| state & STOPPED_BIT != 0)
}

/// The text of a string value's data (UTF-16 little-endian) up to its
/// first NUL, as Windows reads the command it starts; `None` for data
/// that is not such text.
fn string_data(data: &[u8]) -> Option<String> {
    let (pairs, rest) = data.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16(&units).ok()
}

/// A `REG_SZ` value's data: UTF-16 little-endian with its terminating NUL.
fn reg_sz(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// HKCU itself.
pub struct Hkcu;

impl UserValues for Hkcu {
    fn read(&self, key: &str, name: &str) -> Result<Option<Value>, String> {
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        // Any type, as stored: a REG_EXPAND_SZ is neither expanded nor
        // reported as REG_SZ.
        let flags = RRF_RT_ANY | RRF_NOEXPAND;
        for _ in 0..READ_TRIES {
            let mut size = 0u32;
            // SAFETY: a size query: no buffer, a valid out-pointer.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    &name,
                    flags,
                    None,
                    None,
                    Some(&raw mut size),
                )
            };
            match status {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_SUCCESS => {}
                other => return Err(os_message(other)),
            }
            let mut data = vec![0u8; size as usize];
            let mut kind = REG_VALUE_TYPE::default();
            // SAFETY: the buffer is writable for `size` bytes, as passed;
            // the type and size are valid out-pointers.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    &name,
                    flags,
                    Some(&raw mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&raw mut size),
                )
            };
            match status {
                ERROR_SUCCESS => {
                    data.truncate(size as usize);
                    return Ok(Some(Value { kind, data }));
                }
                ERROR_FILE_NOT_FOUND => return Ok(None),
                // It grew in between: ask again.
                ERROR_MORE_DATA => {}
                other => return Err(os_message(other)),
            }
        }
        Err(os_message(ERROR_MORE_DATA))
    }

    fn write_string(&self, key: &str, name: &str, text: &str) -> Result<(), String> {
        let mut handle = HKEY::default();
        // SAFETY: a plain create-or-open with a valid out-pointer; the key
        // is closed by `OpenKey`.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &raw mut handle,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(os_message(status));
        }
        let key = OpenKey(handle);
        key.set(name, REG_SZ, &reg_sz(text))
    }

    fn write_bytes_if_key_exists(
        &self,
        key: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<bool, String> {
        let mut handle = HKEY::default();
        // SAFETY: a plain open with a valid out-pointer; the key is closed
        // by `OpenKey`.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                None,
                KEY_SET_VALUE,
                &raw mut handle,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => Ok(false),
            ERROR_SUCCESS => OpenKey(handle).set(name, REG_BINARY, bytes).map(|()| true),
            other => Err(os_message(other)),
        }
    }

    fn delete(&self, key: &str, name: &str) -> Result<(), String> {
        // SAFETY: plain strings alive for the call.
        let status = unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name))
        };
        match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            other => Err(os_message(other)),
        }
    }
}

/// An open key, closed on drop.
struct OpenKey(HKEY);

impl OpenKey {
    fn set(
        &self,
        name: &str,
        kind: windows::Win32::System::Registry::REG_VALUE_TYPE,
        data: &[u8],
    ) -> Result<(), String> {
        // SAFETY: the key is open for KEY_SET_VALUE; the name and data
        // live for the call.
        let status =
            unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, kind, Some(data)) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(os_message(status))
        }
    }
}

impl Drop for OpenKey {
    fn drop(&mut self) {
        // SAFETY: opened above and closed once, here.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn os_message(status: WIN32_ERROR) -> String {
    windows::core::Error::from(status.to_hresult()).message()
}

#[cfg(test)]
mod tests;
