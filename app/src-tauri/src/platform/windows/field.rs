//! The input field kept from the copy to the paste (see
//! `crate::textio::field`). Not read on Windows yet: no field is ever kept,
//! so every paste goes ahead as before the check
//! (`field_check=copy-unreadable` in the log).

use super::apps::Target;
use crate::platform::{FieldLook, FieldMatch};

// Stub from the Mac (not compiled there): replace with the UIA RuntimeId.
/// The input field in focus at the copy.
// Never built until the stub is replaced.
#[allow(dead_code)]
pub struct FocusedField;

impl FocusedField {
    // Stub from the Mac (not compiled there): replace with the UIA RuntimeId.
    /// The platform role at the copy, for the log.
    pub fn role(&self) -> Option<&str> {
        None
    }
}

// Stub from the Mac (not compiled there): replace with the UIA RuntimeId.
/// Always `None`: no field is read, so none is compared at the paste.
pub fn focused_field(_target: &Target) -> Option<FocusedField> {
    None
}

// Stub from the Mac (not compiled there): replace with the UIA RuntimeId.
/// Never reached while [`focused_field`] returns `None`.
pub fn same_field(_target: &Target, _at_copy: &FocusedField) -> FieldLook {
    FieldLook {
        matched: FieldMatch::Unreadable,
        role: None,
    }
}
