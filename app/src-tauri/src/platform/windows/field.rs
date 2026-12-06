//! The input field kept from the copy to the paste (see
//! `crate::textio::field`): the focused UI Automation element, known by its
//! process and its RuntimeId. Windows keeps an element's RuntimeId for as
//! long as the element lives, and no two live elements share one, so the
//! same id in the same process is the same field. Only those numbers and
//! the control type (for the log) are read, never the field's text.
//!
//! One look is one UI Automation request: the focused element with its
//! process, RuntimeId and control type cached, then read from the cache.
//! So a hung app holds a look for one 500 ms timeout (`focus`), plus
//! creating the automation object in this process.
//!
//! An app that rebuilds the element of the same visible field while the
//! window is open gives it a new RuntimeId, and the paste is then refused
//! as another field: `field_check=different` with both control types in
//! the log shows which apps do that.

use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
    SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VariantClear, VARENUM, VARIANT, VT_ARRAY, VT_I4};
use windows::Win32::UI::Accessibility::{
    UIA_ControlTypePropertyId, UIA_ProcessIdPropertyId, UIA_RuntimeIdPropertyId,
};

use super::apps::Target;
use super::com::ComApartment;
use super::focus::{automation, control_type_name};
use crate::platform::{FieldLook, FieldMatch};

/// Longest RuntimeId taken (real ones have 2 to 4 parts); a longer array
/// is not a RuntimeId.
const MAX_RUNTIME_ID_PARTS: usize = 64;
/// The VARIANT tag of a RuntimeId: an array of 4-byte signed integers.
const INT_ARRAY: VARENUM = VARENUM(VT_ARRAY.0 | VT_I4.0);

/// The input field in focus at the copy. Plain numbers and a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusedField {
    pid: u32,
    runtime_id: Vec<i32>,
    /// The control type's name, for the log.
    role: Option<String>,
}

impl FocusedField {
    /// The UI Automation control type at the copy, for the log.
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }
}

/// The element in focus, if it is in `target`'s process (or the process
/// drawing its content) and can be told apart by its RuntimeId; `None`
/// otherwise, and the paste then goes ahead unchecked.
pub fn focused_field(target: &Target) -> Option<FocusedField> {
    look().filter(|field| target.owns_process(field.pid))
}

/// The element in focus now, compared with the copy's. Not filtered by
/// `target`: an element of another process is simply another field.
pub fn same_field(_target: &Target, at_copy: &FocusedField) -> FieldLook {
    match look() {
        Some(now) => FieldLook {
            matched: compare(at_copy, &now),
            role: now.role,
        },
        None => FieldLook {
            matched: FieldMatch::Unreadable,
            role: None,
        },
    }
}

/// Same only for the same process and RuntimeId: another process, or
/// another element of the same one, is another field.
fn compare(at_copy: &FocusedField, now: &FocusedField) -> FieldMatch {
    if at_copy.pid == now.pid && at_copy.runtime_id == now.runtime_id {
        FieldMatch::Same
    } else {
        FieldMatch::Different
    }
}

/// The focused element's process, RuntimeId and control type. `None` when
/// either of the first two cannot be read, or the RuntimeId is empty.
fn look() -> Option<FocusedField> {
    let _apartment = ComApartment::multithreaded();
    let automation = automation().ok()?;
    // SAFETY: COM calls on this thread's apartment (held above); every
    // interface is released on drop, before it. The RuntimeId VARIANT is
    // read once, then cleared, which frees its array.
    let (pid, runtime_id, role) = unsafe {
        let request = automation.CreateCacheRequest().ok()?;
        for property in [
            UIA_ProcessIdPropertyId,
            UIA_RuntimeIdPropertyId,
            UIA_ControlTypePropertyId,
        ] {
            request.AddProperty(property).ok()?;
        }
        let element = automation.GetFocusedElementBuildCache(&request).ok()?;
        let mut value = element
            .GetCachedPropertyValue(UIA_RuntimeIdPropertyId)
            .ok()?;
        let runtime_id = int_array(&value);
        let _cleared = VariantClear(&raw mut value);
        let pid = element
            .CachedProcessId()
            .ok()
            .and_then(|pid| u32::try_from(pid).ok());
        let role = element.CachedControlType().ok().map(control_type_name);
        (pid?, runtime_id?, role)
    };
    (!runtime_id.is_empty()).then_some(FocusedField {
        pid,
        runtime_id,
        role,
    })
}

/// The integers of a VARIANT holding an array of VT_I4 (a RuntimeId);
/// `None` for any other value. The VARIANT keeps its array.
///
/// # Safety
/// `value` is a VARIANT as UI Automation returned it, not yet cleared.
unsafe fn int_array(value: &VARIANT) -> Option<Vec<i32>> {
    // SAFETY: the tag is read first, and the array only when the tag says
    // the union holds one.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != INT_ARRAY {
            return None;
        }
        read_ints(inner.Anonymous.parray)
    }
}

/// Copies a one-dimensional VT_I4 array of at most
/// [`MAX_RUNTIME_ID_PARTS`] elements. `None` for a null array or any other
/// shape, type or size. The caller keeps and frees the array.
///
/// # Safety
/// `array` is null or a valid SAFEARRAY that stays alive during the call.
unsafe fn read_ints(array: *const SAFEARRAY) -> Option<Vec<i32>> {
    if array.is_null() {
        return None;
    }
    // SAFETY: the descriptor is valid (the caller's promise). Its data is
    // read only between access and unaccess, as `len` 4-byte elements,
    // `len` being the array's own element count.
    unsafe {
        let descriptor = &*array;
        if descriptor.cDims != 1 || descriptor.cbElements != 4 {
            return None;
        }
        if SafeArrayGetVartype(array).ok()? != VT_I4 {
            return None;
        }
        let lower = SafeArrayGetLBound(array, 1).ok()?;
        let upper = SafeArrayGetUBound(array, 1).ok()?;
        let len = usize::try_from(i64::from(upper) - i64::from(lower) + 1).ok()?;
        let count = usize::try_from(descriptor.rgsabound[0].cElements).ok()?;
        if len != count || len > MAX_RUNTIME_ID_PARTS {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }
        let mut data = std::ptr::null_mut();
        SafeArrayAccessData(array, &raw mut data).ok()?;
        let ints =
            (!data.is_null()).then(|| std::slice::from_raw_parts(data.cast::<i32>(), len).to_vec());
        let _unaccessed = SafeArrayUnaccessData(array);
        ints
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::SAFEARRAYBOUND;
    use windows::Win32::System::Ole::{SafeArrayCreate, SafeArrayCreateVector, SafeArrayDestroy};
    use windows::Win32::System::Variant::{VT_I2, VT_R4};

    use super::*;

    fn field(pid: u32, runtime_id: &[i32]) -> FocusedField {
        FocusedField {
            pid,
            runtime_id: runtime_id.to_vec(),
            role: Some("Edit".to_owned()),
        }
    }

    #[test]
    fn only_the_same_process_and_runtime_id_is_the_same_field() {
        let at_copy = field(10, &[42, 0x1_0234, 7]);
        assert_eq!(
            compare(&at_copy, &field(10, &[42, 0x1_0234, 7])),
            FieldMatch::Same
        );
        // The role is for the log only.
        let mut other_role = field(10, &[42, 0x1_0234, 7]);
        other_role.role = Some("Document".to_owned());
        assert_eq!(compare(&at_copy, &other_role), FieldMatch::Same);
        assert_eq!(
            compare(&at_copy, &field(10, &[42, 0x1_0234, 8])),
            FieldMatch::Different
        );
        assert_eq!(
            compare(&at_copy, &field(10, &[42, 0x1_0234])),
            FieldMatch::Different
        );
        assert_eq!(
            compare(&at_copy, &field(11, &[42, 0x1_0234, 7])),
            FieldMatch::Different
        );
    }

    /// A vector of `vt` from `lower`, filled with `values` (4-byte types
    /// only), read with [`read_ints`] and destroyed.
    fn read_vector(vt: VARENUM, lower: i32, values: &[i32]) -> Option<Vec<i32>> {
        let count = u32::try_from(values.len()).expect("small");
        // SAFETY: a new array, filled within its size, read, then destroyed
        // once.
        unsafe {
            let array = SafeArrayCreateVector(vt, lower, count);
            assert!(!array.is_null());
            if !values.is_empty() {
                let mut data = std::ptr::null_mut();
                SafeArrayAccessData(array, &raw mut data).expect("access");
                std::ptr::copy_nonoverlapping(values.as_ptr(), data.cast::<i32>(), values.len());
                SafeArrayUnaccessData(array).expect("unaccess");
            }
            let ints = read_ints(array);
            SafeArrayDestroy(array).expect("destroy");
            ints
        }
    }

    #[test]
    fn a_runtime_id_array_is_read_whatever_its_lower_bound() {
        let id = [42, 0x1_0234, -7];
        assert_eq!(read_vector(VT_I4, 0, &id), Some(id.to_vec()));
        assert_eq!(read_vector(VT_I4, 1, &id), Some(id.to_vec()));
        assert_eq!(read_vector(VT_I4, 0, &[]), Some(Vec::new()));
    }

    #[test]
    fn anything_but_a_small_one_dimensional_int_array_is_refused() {
        // SAFETY: a null pointer is allowed.
        assert_eq!(unsafe { read_ints(std::ptr::null()) }, None);
        // Same element size, another type.
        assert_eq!(read_vector(VT_R4, 0, &[1, 2]), None);
        let too_long = [1; MAX_RUNTIME_ID_PARTS + 1];
        assert_eq!(read_vector(VT_I4, 0, &too_long), None);
        let longest = [1; MAX_RUNTIME_ID_PARTS];
        assert_eq!(read_vector(VT_I4, 0, &longest), Some(longest.to_vec()));
        // SAFETY: new arrays, read, then destroyed once.
        unsafe {
            let short = SafeArrayCreateVector(VT_I2, 0, 2);
            assert_eq!(read_ints(short), None);
            SafeArrayDestroy(short).expect("destroy");
            let bounds = [SAFEARRAYBOUND {
                cElements: 2,
                lLbound: 0,
            }; 2];
            let square = SafeArrayCreate(VT_I4, 2, bounds.as_ptr());
            assert!(!square.is_null());
            assert_eq!(read_ints(square), None);
            SafeArrayDestroy(square).expect("destroy");
        }
    }

    /// Whatever has focus while the tests run, read twice: it is the same
    /// field both times. Skipped where nothing can be read (no desktop).
    #[test]
    fn the_element_in_focus_compares_equal_to_itself() {
        let (Some(first), Some(second)) = (look(), look()) else {
            return;
        };
        assert!(!first.runtime_id.is_empty());
        assert_eq!(compare(&first, &second), FieldMatch::Same);
    }
}
