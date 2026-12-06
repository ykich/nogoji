//! macOS: the focused element of an app, through the Accessibility API.
//! Only its AXRole is read (never its text), and translated to the
//! OS-neutral [`ElementRole`] that `crate::select_all` decides on. A
//! Windows version would do the same with UI Automation. Plain C calls, so any thread will do;
//! a short messaging timeout keeps a hung app from blocking the flow.
//!
//! The focused element itself is also kept from the copy to the paste
//! ([`FocusedField`]), to tell whether the same input field is in focus
//! again; two of them are compared with `CFEqual`, nothing is read.

use std::ptr::NonNull;

use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CFType};

use super::apps::Target;
use crate::platform::{FieldLook, FieldMatch};
use crate::select_all::{ElementRole, FocusInfo};

const ATTRIBUTE_FOCUSED: &str = "AXFocusedUIElement";
const ATTRIBUTE_ROLE: &str = "AXRole";
const AX_TEXT_FIELD: &str = "AXTextField";
const AX_TEXT_AREA: &str = "AXTextArea";
const AX_COMBO_BOX: &str = "AXComboBox";
const AX_SECURE_TEXT_FIELD: &str = "AXSecureTextField";
const ATTRIBUTE_SUBROLE: &str = "AXSubrole";
/// Role names written to the log as they are; any other is quoted.
const KNOWN_ROLES: [&str; 12] = [
    "AXTextField",
    "AXTextArea",
    "AXComboBox",
    "AXWebArea",
    "AXButton",
    "AXGroup",
    "AXWindow",
    "AXList",
    "AXStaticText",
    "AXScrollArea",
    "AXTable",
    "AXApplication",
];

/// The role for the log: a known name as is, anything else `{:?}`-quoted
/// (an app could report any string).
pub fn loggable_role(role: Option<&str>) -> String {
    match role {
        None => "<none>".to_owned(),
        Some(name) if KNOWN_ROLES.contains(&name) => name.to_owned(),
        Some(other) => format!("{other:?}"),
    }
}
/// Seconds an Accessibility request may take before it gives up.
const MESSAGING_TIMEOUT_SECONDS: f32 = 0.5;

/// AXRole of the focused element of `target`. `role: None` when it
/// cannot be told (no focused element, no permission, a timeout, or an app
/// that does not expose its accessibility tree).
pub fn focused_element(target: &Target) -> FocusInfo {
    let focused = focused_ax_element(target);
    let role = focused
        .as_ref()
        .and_then(|focused| copy_string(focused, ATTRIBUTE_ROLE));
    let subrole = focused
        .as_ref()
        .and_then(|focused| copy_string(focused, ATTRIBUTE_SUBROLE));
    FocusInfo {
        role: role
            .as_deref()
            .map(|role| element_role(role, subrole.as_deref())),
        platform_role: role,
        secure_input: secure_input_enabled(),
    }
}

/// The focused element of `target` (its AXFocusedUIElement), with the
/// short messaging timeout set on it. `None` when it cannot be told (see
/// [`focused_element`]).
fn focused_ax_element(target: &Target) -> Option<CFRetained<AXUIElement>> {
    // SAFETY: `pid` is a plain process id; the element is a CF object owned
    // by `CFRetained` and released on drop.
    let app = unsafe { AXUIElement::new_application(target.pid) };
    set_timeout(&app);
    let focused = copy_attribute(&app, ATTRIBUTE_FOCUSED)
        .and_then(|value| value.downcast::<AXUIElement>().ok())?;
    // The timeout is per element: the focused one needs its own.
    set_timeout(&focused);
    Some(focused)
}

/// The input field in focus at the copy, compared at the paste (see
/// `crate::textio::field`). Holds the element only as an identity, plus its
/// AXRole read at the copy for the log; its text, title and value are never
/// read.
pub struct FocusedField {
    element: CFRetained<AXUIElement>,
    role: Option<String>,
}

impl FocusedField {
    /// The AXRole at the copy, for the log through [`loggable_role`].
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }
}

// SAFETY: an AXUIElement is a CF token (a pid and an element id), not tied
// to a thread: CFRetain / CFRelease are thread-safe, and the AX calls are
// plain C that any thread may make (see the header and the threading table
// in `platform/macos/mod.rs`). Its only change, the messaging timeout, is
// set in `focused_ax_element` before it is wrapped here; afterwards the only
// use is `CFEqual`, which reads the token without changing it (the role is
// read once, before wrapping, and kept as a `String`). Apple does
// not document AXUIElement as thread-safe: this rests on the same practice
// as the rest of this file (AX from the flow thread). It is kept in the
// session's shared state, so it crosses from the flow thread into a mutex.
unsafe impl Send for FocusedField {}
// SAFETY: see `Send` above; a shared `&FocusedField` only allows `CFEqual`.
unsafe impl Sync for FocusedField {}

/// The focused element of `target` as a [`FocusedField`], or `None` when it
/// cannot be read.
pub fn focused_field(target: &Target) -> Option<FocusedField> {
    focused_ax_element(target).map(|element| FocusedField {
        role: copy_string(&element, ATTRIBUTE_ROLE),
        element,
    })
}

/// Whether `target`'s focused element is `at_copy` again (`CFEqual`: same
/// process and same element), with its AXRole for the log. An element of
/// another process is never equal.
pub fn same_field(target: &Target, at_copy: &FocusedField) -> FieldLook {
    let Some(now) = focused_ax_element(target) else {
        return FieldLook {
            matched: FieldMatch::Unreadable,
            role: None,
        };
    };
    let matched = if *now == *at_copy.element {
        FieldMatch::Same
    } else {
        FieldMatch::Different
    };
    FieldLook {
        matched,
        role: copy_string(&now, ATTRIBUTE_ROLE),
    }
}

fn set_timeout(element: &AXUIElement) {
    // SAFETY: setting a timeout on a valid element has no other effect. A
    // failure only means the default (longer) timeout stays.
    let _timeout_set = unsafe { element.set_messaging_timeout(MESSAGING_TIMEOUT_SECONDS) };
}

fn copy_string(element: &AXUIElement, name: &'static str) -> Option<String> {
    copy_attribute(element, name)
        .and_then(|value| value.downcast::<CFString>().ok())
        .map(|text| text.to_string())
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    /// Carbon (HIToolbox): true while some app has secure event input on,
    /// i.e. a password is being typed.
    fn IsSecureEventInputEnabled() -> u8;
}

fn secure_input_enabled() -> bool {
    // SAFETY: a plain query without arguments; returns a C Boolean.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// AXRole → OS-neutral role. Web text fields and `contenteditable` areas
/// report these roles too, when the browser exposes them.
pub fn element_role(ax_role: &str, ax_subrole: Option<&str>) -> ElementRole {
    if ax_subrole == Some(AX_SECURE_TEXT_FIELD) {
        return ElementRole::SecureTextField;
    }
    match ax_role {
        AX_TEXT_FIELD => ElementRole::TextField,
        AX_TEXT_AREA => ElementRole::TextArea,
        AX_COMBO_BOX => ElementRole::ComboBox,
        _ => ElementRole::Other,
    }
}

/// One attribute value, or `None` on any AX error.
fn copy_attribute(element: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let attribute = CFString::from_static_str(name);
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: `value` is a valid out-pointer; on success it holds a +1
    // reference ("Copy" rule), which `CFRetained::from_raw` takes over.
    let error = unsafe { element.copy_attribute_value(&attribute, NonNull::from(&mut value)) };
    if error != AXError::Success {
        return None;
    }
    let value = NonNull::new(value.cast_mut())?;
    // SAFETY: see above; the reference is owned exactly once.
    Some(unsafe { CFRetained::from_raw(value) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ax_text_roles_map_to_editable_roles() {
        assert_eq!(element_role("AXTextField", None), ElementRole::TextField);
        assert_eq!(element_role("AXTextArea", None), ElementRole::TextArea);
        assert_eq!(element_role("AXComboBox", None), ElementRole::ComboBox);
        assert_eq!(
            element_role("AXTextField", Some("AXSearchField")),
            ElementRole::TextField
        );
    }

    #[test]
    fn a_password_field_is_a_secure_text_field() {
        assert_eq!(
            element_role("AXTextField", Some("AXSecureTextField")),
            ElementRole::SecureTextField
        );
    }

    #[test]
    fn other_ax_roles_map_to_other() {
        for role in [
            "AXWebArea",
            "AXButton",
            "AXGroup",
            "AXWindow",
            "AXList",
            "AXStaticText",
            "",
        ] {
            assert_eq!(element_role(role, None), ElementRole::Other, "{role:?}");
        }
    }

    #[test]
    fn only_known_role_names_reach_the_log_verbatim() {
        assert_eq!(loggable_role(Some("AXTextArea")), "AXTextArea");
        assert_eq!(loggable_role(Some("AXWebArea")), "AXWebArea");
        assert_eq!(loggable_role(None), "<none>");
        // Anything else is quoted, so it cannot pass for a log field or line.
        assert_eq!(loggable_role(Some("Weird\nrole=x")), "\"Weird\\nrole=x\"");
    }
}
