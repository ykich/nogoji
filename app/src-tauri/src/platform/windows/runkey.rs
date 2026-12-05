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
}

/// Task Manager lets the item start: no mark, a mark too short to hold a
/// time, or a mark whose last 8 bytes (the time it was stopped) are zero.
/// The same rule as auto-launch 0.6.0 (`last_eight_bytes_all_zeros`).
fn approved(mark: Option<&[u8]>) -> bool {
    match mark {
        Some(bytes) if bytes.len() >= STOPPED_AT_LEN => bytes[bytes.len() - STOPPED_AT_LEN..]
            .iter()
            .all(|byte| *byte == 0),
        _ => true,
    }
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
mod tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    #[test]
    fn a_string_value_is_utf16_with_its_nul() {
        assert_eq!(reg_sz("\"C:\\a\""), b"\"\0C\0:\0\\\0a\0\"\0\0\0".to_vec());
        // A kanji is one unit, low byte first.
        assert_eq!(reg_sz("漢"), vec![0x22, 0x6F, 0, 0]);
        assert_eq!(reg_sz(""), vec![0, 0]);
    }

    /// HKCU in memory: the keys that exist and the values in them.
    #[derive(Default)]
    struct FakeValues {
        keys: RefCell<BTreeSet<String>>,
        values: RefCell<BTreeMap<(String, String), Vec<u8>>>,
    }

    impl FakeValues {
        fn with_keys(keys: &[&str]) -> Self {
            let fake = Self::default();
            fake.keys
                .borrow_mut()
                .extend(keys.iter().map(|key| (*key).to_owned()));
            fake
        }

        fn put(&self, key: &str, name: &str, data: &[u8]) {
            self.keys.borrow_mut().insert(key.to_owned());
            self.values
                .borrow_mut()
                .insert((key.to_owned(), name.to_owned()), data.to_vec());
        }

        fn get(&self, key: &str, name: &str) -> Option<Vec<u8>> {
            self.values
                .borrow()
                .get(&(key.to_owned(), name.to_owned()))
                .cloned()
        }
    }

    impl UserValues for FakeValues {
        fn read(&self, key: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.get(key, name))
        }
        fn write_string(&self, key: &str, name: &str, text: &str) -> Result<(), String> {
            self.put(key, name, text.as_bytes());
            Ok(())
        }
        fn write_bytes_if_key_exists(
            &self,
            key: &str,
            name: &str,
            bytes: &[u8],
        ) -> Result<bool, String> {
            if !self.keys.borrow().contains(key) {
                return Ok(false);
            }
            self.put(key, name, bytes);
            Ok(true)
        }
        fn delete(&self, key: &str, name: &str) -> Result<(), String> {
            self.values
                .borrow_mut()
                .remove(&(key.to_owned(), name.to_owned()));
            Ok(())
        }
    }

    const COMMAND: &str = r#""C:\Program Files\nogoji\nogoji.exe""#;
    const STOPPED: [u8; 12] = [
        0x03, 0, 0, 0, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x01,
    ];

    fn item(values: FakeValues) -> SignInItem<FakeValues> {
        SignInItem { values }
    }

    #[test]
    fn enable_writes_the_command_alone_and_allows_it_in_task_manager() {
        let item = item(FakeValues::with_keys(&[APPROVED_KEY]));
        item.enable(COMMAND).expect("enable");
        assert_eq!(
            item.values.get(RUN_KEY, RUN_VALUE_NAME).as_deref(),
            Some(COMMAND.as_bytes())
        );
        assert_eq!(
            item.values.get(APPROVED_KEY, RUN_VALUE_NAME).as_deref(),
            Some(&APPROVED_ENABLED[..])
        );
        assert_eq!(item.is_enabled(), Ok(true));
    }

    #[test]
    fn enable_overrides_an_earlier_stop_in_task_manager() {
        let values = FakeValues::default();
        values.put(APPROVED_KEY, RUN_VALUE_NAME, &STOPPED);
        let item = item(values);
        item.enable(COMMAND).expect("enable");
        assert_eq!(item.is_enabled(), Ok(true));
    }

    #[test]
    fn without_task_managers_key_nothing_but_the_run_value_is_written() {
        let item = item(FakeValues::default());
        item.enable(COMMAND).expect("enable");
        assert_eq!(item.values.get(APPROVED_KEY, RUN_VALUE_NAME), None);
        assert!(!item.values.keys.borrow().contains(APPROVED_KEY));
        assert_eq!(item.is_enabled(), Ok(true));
    }

    #[test]
    fn disable_removes_only_the_run_value() {
        let item = item(FakeValues::with_keys(&[APPROVED_KEY]));
        item.enable(COMMAND).expect("enable");
        item.disable().expect("disable");
        assert_eq!(item.values.get(RUN_KEY, RUN_VALUE_NAME), None);
        assert!(item.values.get(APPROVED_KEY, RUN_VALUE_NAME).is_some());
        assert_eq!(item.is_enabled(), Ok(false));
        // Already off: still fine.
        item.disable().expect("disable again");
    }

    #[test]
    fn a_value_stopped_in_task_manager_is_off() {
        let values = FakeValues::default();
        values.put(RUN_KEY, RUN_VALUE_NAME, COMMAND.as_bytes());
        values.put(APPROVED_KEY, RUN_VALUE_NAME, &STOPPED);
        assert_eq!(item(values).is_enabled(), Ok(false));
    }

    #[test]
    fn task_managers_mark_follows_auto_launchs_rule() {
        assert!(approved(None));
        assert!(approved(Some(&APPROVED_ENABLED)));
        // Too short to hold a time.
        assert!(approved(Some(&[0x03, 0, 0])));
        // Only the last 8 bytes count.
        assert!(approved(Some(&[
            0x07, 0x01, 0x02, 0x03, 0, 0, 0, 0, 0, 0, 0, 0
        ])));
        assert!(!approved(Some(&STOPPED)));
        assert!(!approved(Some(&[0, 0, 0, 0, 0, 0, 0, 1])));
    }
}
