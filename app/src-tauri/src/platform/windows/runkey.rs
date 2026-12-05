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
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_ANY,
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

/// A stopped item carries the time it was stopped in its last 8 bytes.
const STOPPED_AT_LEN: usize = 8;

/// The bit of the mark's first byte that Task Manager sets for a stopped
/// item (01, 03, 07).
const STOPPED_BIT: u8 = 0x01;

/// How often a value that grows between the size query and the read is
/// asked for again.
const READ_TRIES: usize = 3;

/// The HKCU values the item needs. Errors are the OS's own words.
pub trait UserValues {
    /// The value's data; `Ok(None)` when the value or its key is missing.
    fn read(&self, key: &str, name: &str) -> Result<Option<Vec<u8>>, String>;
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
        Ok(approved(approval.as_deref()))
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

    /// The Run value holds exactly `command`, as [`Self::enable`] writes
    /// it.
    pub fn holds(&self, command: &str) -> Result<bool, String> {
        Ok(self.values.read(RUN_KEY, RUN_VALUE_NAME)? == Some(reg_sz(command)))
    }
}

/// Task Manager lets the item start. Its mark is a state byte, three zero
/// bytes, and the time the item was stopped (8 bytes, zero when on). The
/// state's lowest bit means stopped: on a Windows 11 PC (2026-12-05) Task
/// Manager showed 02 as on and 01 and 03 as off, 01 also with a zero time
/// (so the time alone, auto-launch 0.6.0's `last_eight_bytes_all_zeros`,
/// would read that stop as on). Off when that bit is set, in a mark of any
/// length, or when the time is not zero. No mark is on, and so is one too
/// short to hold a time whose state bit is clear.
fn approved(mark: Option<&[u8]>) -> bool {
    let Some(bytes) = mark else {
        return true;
    };
    let state_off = bytes.first().is_some_and(|state| state & STOPPED_BIT != 0);
    let stopped_at = bytes.len() >= STOPPED_AT_LEN
        && bytes[bytes.len() - STOPPED_AT_LEN..]
            .iter()
            .any(|byte| *byte != 0);
    !state_off && !stopped_at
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
    fn read(&self, key: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        for _ in 0..READ_TRIES {
            let mut size = 0u32;
            // SAFETY: a size query: no buffer, a valid out-pointer.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    &name,
                    RRF_RT_ANY,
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
            // SAFETY: the buffer is writable for `size` bytes, as passed.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    &name,
                    RRF_RT_ANY,
                    None,
                    Some(data.as_mut_ptr().cast()),
                    Some(&raw mut size),
                )
            };
            match status {
                ERROR_SUCCESS => {
                    data.truncate(size as usize);
                    return Ok(Some(data));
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
