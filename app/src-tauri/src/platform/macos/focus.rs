//! macOS: the focused element of an app, through the Accessibility API.
//! Only its AXRole is read (never its text), and translated to the
//! OS-neutral [`ElementRole`] that `crate::select_all` decides on. A
//! Windows version would do the same with UI Automation. Plain C calls, so any thread will do;
//! a short messaging timeout keeps a hung app from blocking the flow.

use std::ptr::NonNull;

use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CFType};

use super::apps::Target;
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
    // SAFETY: `pid` is a plain process id; the element is a CF object owned
    // by `CFRetained` and released on drop.
    let app = unsafe { AXUIElement::new_application(target.pid) };
    set_timeout(&app);
    let focused = copy_attribute(&app, ATTRIBUTE_FOCUSED)
        .and_then(|value| value.downcast::<AXUIElement>().ok());
    if let Some(focused) = &focused {
        // The timeout is per element: the focused one needs its own.
        set_timeout(focused);
    }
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
