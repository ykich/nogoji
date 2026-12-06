use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use windows::Win32::System::Registry::{REG_EXPAND_SZ, REG_MULTI_SZ};

use super::*;

#[test]
fn a_string_value_is_utf16_with_its_nul() {
    assert_eq!(reg_sz("\"C:\\a\""), b"\"\0C\0:\0\\\0a\0\"\0\0\0".to_vec());
    // A kanji is one unit, low byte first.
    assert_eq!(reg_sz("漢"), vec![0x22, 0x6F, 0, 0]);
    assert_eq!(reg_sz(""), vec![0, 0]);
}

#[test]
fn a_string_values_text_ends_before_its_nuls() {
    // Several NULs at the end, as a value written with a padded size.
    assert_eq!(string_data(b"a\0b\0\0\0\0\0\0\0").as_deref(), Some("ab"));
    // None at all: RegGetValueW adds one, but a value may lack it.
    assert_eq!(string_data(b"a\0b\0").as_deref(), Some("ab"));
    assert_eq!(string_data(b"").as_deref(), Some(""));
    // The text ends at the first NUL, as Windows reads the command.
    assert_eq!(string_data(b"a\0\0\0b\0\0\0").as_deref(), Some("a"));
}

#[test]
fn letter_case_is_ignored_as_the_file_system_ignores_it() {
    assert!(same_ignoring_case(r"C:\Kit\N.exe", r"c:\kIT\n.EXE"));
    assert!(same_ignoring_case("ÄÖ", "äö"));
    // The Kelvin sign lowercases to `k`, but Windows keeps it apart.
    assert!(!same_ignoring_case("\u{212A}it", "kit"));
    assert!(!same_ignoring_case("kit", "kit "));
}

/// One registry call of the fake, to fail on demand and to see the
/// order of the writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Read,
    WriteString,
    WriteBytes,
    Delete,
}

/// HKCU in memory: the keys that exist and the values in them, as
/// `Hkcu` stores them (strings through `reg_sz`).
#[derive(Default)]
struct FakeValues {
    keys: RefCell<BTreeSet<String>>,
    values: RefCell<BTreeMap<(String, String), Value>>,
    /// The call that fails, if any.
    failing: Option<Call>,
    /// The writes made, in order.
    writes: RefCell<Vec<Call>>,
}

impl FakeValues {
    fn with_keys(keys: &[&str]) -> Self {
        let fake = Self::default();
        fake.keys
            .borrow_mut()
            .extend(keys.iter().map(|key| (*key).to_owned()));
        fake
    }

    fn failing(self, call: Call) -> Self {
        Self {
            failing: Some(call),
            ..self
        }
    }

    /// Stores a binary value, as Task Manager writes its marks.
    fn put(&self, key: &str, name: &str, data: &[u8]) {
        self.put_typed(key, name, REG_BINARY, data);
    }

    fn put_typed(&self, key: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) {
        self.keys.borrow_mut().insert(key.to_owned());
        self.values.borrow_mut().insert(
            (key.to_owned(), name.to_owned()),
            Value {
                kind,
                data: data.to_vec(),
            },
        );
    }

    fn get(&self, key: &str, name: &str) -> Option<Vec<u8>> {
        self.values
            .borrow()
            .get(&(key.to_owned(), name.to_owned()))
            .map(|value| value.data.clone())
    }

    fn call(&self, call: Call) -> Result<(), String> {
        if self.failing == Some(call) {
            return Err(format!("{call:?} failed"));
        }
        if call != Call::Read {
            self.writes.borrow_mut().push(call);
        }
        Ok(())
    }
}

impl UserValues for FakeValues {
    fn read(&self, key: &str, name: &str) -> Result<Option<Value>, String> {
        self.call(Call::Read)?;
        Ok(self
            .values
            .borrow()
            .get(&(key.to_owned(), name.to_owned()))
            .cloned())
    }
    fn write_string(&self, key: &str, name: &str, text: &str) -> Result<(), String> {
        self.call(Call::WriteString)?;
        self.put_typed(key, name, REG_SZ, &reg_sz(text));
        Ok(())
    }
    fn write_bytes_if_key_exists(
        &self,
        key: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<bool, String> {
        self.call(Call::WriteBytes)?;
        if !self.keys.borrow().contains(key) {
            return Ok(false);
        }
        self.put(key, name, bytes);
        Ok(true)
    }
    fn delete(&self, key: &str, name: &str) -> Result<(), String> {
        self.call(Call::Delete)?;
        self.values
            .borrow_mut()
            .remove(&(key.to_owned(), name.to_owned()));
        Ok(())
    }
}

const COMMAND: &str = r#""C:\Program Files\nogoji\nogoji.exe""#;
/// A mark Task Manager wrote when the user stopped an item: state 03,
/// then the time.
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
        item.values.get(RUN_KEY, RUN_VALUE_NAME),
        Some(reg_sz(COMMAND))
    );
    assert_eq!(
        item.values.get(APPROVED_KEY, RUN_VALUE_NAME).as_deref(),
        Some(&APPROVED_ENABLED[..])
    );
    assert_eq!(item.is_enabled(), Ok(true));
}

#[test]
fn enable_marks_the_item_allowed_before_it_writes_the_run_value() {
    let item = item(FakeValues::with_keys(&[APPROVED_KEY]));
    item.enable(COMMAND).expect("enable");
    assert_eq!(
        *item.values.writes.borrow(),
        [Call::WriteBytes, Call::WriteString]
    );
}

#[test]
fn a_failed_mark_leaves_no_run_value() {
    let values = FakeValues::with_keys(&[APPROVED_KEY]).failing(Call::WriteBytes);
    values.put(APPROVED_KEY, RUN_VALUE_NAME, &STOPPED);
    let item = item(values);
    assert_eq!(item.enable(COMMAND), Err("WriteBytes failed".to_owned()));
    assert_eq!(item.values.get(RUN_KEY, RUN_VALUE_NAME), None);
    assert_eq!(
        item.values.get(APPROVED_KEY, RUN_VALUE_NAME).as_deref(),
        Some(&STOPPED[..])
    );
}

#[test]
fn a_failed_run_value_write_is_reported() {
    let item = item(FakeValues::with_keys(&[APPROVED_KEY]).failing(Call::WriteString));
    assert_eq!(item.enable(COMMAND), Err("WriteString failed".to_owned()));
    assert_eq!(item.values.get(RUN_KEY, RUN_VALUE_NAME), None);
}

#[test]
fn read_and_delete_errors_are_reported() {
    let item = item(FakeValues::default().failing(Call::Read));
    assert_eq!(item.is_enabled(), Err("Read failed".to_owned()));
    let item = self::item(FakeValues::default().failing(Call::Delete));
    assert_eq!(item.disable(), Err("Delete failed".to_owned()));
}

#[test]
fn the_item_holds_only_the_command_it_was_written_with() {
    let item = item(FakeValues::default());
    assert_eq!(item.holds(COMMAND), Ok(false));
    item.enable(COMMAND).expect("enable");
    assert_eq!(item.holds(COMMAND), Ok(true));
    assert_eq!(item.holds(r#""D:\Apps\nogoji\nogoji.exe""#), Ok(false));
    // Also while Task Manager has it stopped.
    item.values.put(APPROVED_KEY, RUN_VALUE_NAME, &STOPPED);
    assert_eq!(item.holds(COMMAND), Ok(true));
}

#[test]
fn the_held_command_is_compared_without_letter_case_but_whole() {
    let item = item(FakeValues::default());
    item.enable(r#""c:\program files\NOGOJI\nogoji.EXE""#)
        .expect("enable");
    assert_eq!(item.holds(COMMAND), Ok(true));
    item.enable(&format!("{COMMAND} --hidden")).expect("enable");
    assert_eq!(item.holds(COMMAND), Ok(false));
    // Anything after a NUL is not read, by Windows or here.
    let mut padded = reg_sz(COMMAND);
    padded.extend(reg_sz(" --hidden"));
    item.values
        .put_typed(RUN_KEY, RUN_VALUE_NAME, REG_SZ, &padded);
    assert_eq!(item.holds(COMMAND), Ok(true));
    // Not text: an odd number of bytes.
    item.values
        .put_typed(RUN_KEY, RUN_VALUE_NAME, REG_SZ, &[0x22, 0, 0x43]);
    assert_eq!(item.holds(COMMAND), Ok(false));
}

#[test]
fn only_a_plain_string_value_is_held() {
    let item = item(FakeValues::default());
    for kind in [REG_SZ, REG_EXPAND_SZ, REG_BINARY, REG_MULTI_SZ] {
        item.values
            .put_typed(RUN_KEY, RUN_VALUE_NAME, kind, &reg_sz(COMMAND));
        assert_eq!(item.holds(COMMAND), Ok(kind == REG_SZ), "{kind:?}");
    }
}

#[test]
fn a_failed_read_of_the_held_command_is_reported() {
    let item = item(FakeValues::default().failing(Call::Read));
    assert_eq!(item.holds(COMMAND), Err("Read failed".to_owned()));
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
    values.put_typed(RUN_KEY, RUN_VALUE_NAME, REG_SZ, &reg_sz(COMMAND));
    values.put(APPROVED_KEY, RUN_VALUE_NAME, &STOPPED);
    assert_eq!(item(values).is_enabled(), Ok(false));
}

#[test]
fn task_managers_mark_is_read_by_its_state_bit_alone() {
    assert!(approved(None));
    assert!(approved(Some(&[])));
    // Marks as Task Manager wrote them on a Windows 11 PC (2026-12-05),
    // with the state it showed.
    // 「有効」: 02, zero time.
    assert!(approved(Some(&APPROVED_ENABLED)));
    // 「無効」: 03 with a time, 01 with a time, and 01 with a zero time.
    assert!(!approved(Some(&STOPPED)));
    assert!(!approved(Some(&[
        0x01, 0, 0, 0, 0x57, 0xA7, 0x9F, 0x80, 0xA0, 0x76, 0xDD, 0x01
    ])));
    assert!(!approved(Some(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
    // The other states reported for Task Manager: 06 on, 07 off.
    assert!(approved(Some(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
    assert!(!approved(Some(&[0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
    // A time with the bit clear is not read as a stop (not seen; the bit
    // decides), and a short mark is read by its bit too.
    assert!(approved(Some(&[
        0x02, 0, 0, 0, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x01
    ])));
    assert!(!approved(Some(&[0x03, 0, 0])));
    assert!(approved(Some(&[0x02, 0, 0])));
}
