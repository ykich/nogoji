//! The focused element of the target, through UI Automation. Only its
//! control type and whether it is a password field are read (never its
//! text), and translated to the OS-neutral [`ElementRole`] that
//! `crate::select_all` decides on. Runs on the flow's thread, in a COM
//! apartment of its own; short timeouts keep a hung app from blocking the
//! flow.

use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, UIA_ButtonControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId, UIA_DataGridControlTypeId,
    UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
    UIA_GroupControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListControlTypeId,
    UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_TabItemControlTypeId, UIA_TableControlTypeId, UIA_TextControlTypeId,
    UIA_TreeItemControlTypeId, UIA_WindowControlTypeId, UIA_CONTROLTYPE_ID,
};

use super::apps::Target;
use crate::select_all::{ElementRole, FocusInfo};

/// Milliseconds a UI Automation request may take (connection and
/// transaction) before it gives up.
const UIA_TIMEOUT_MS: u32 = 500;

/// Control types logged by name; any other is logged as its number,
/// quoted.
const CONTROL_TYPE_NAMES: [(UIA_CONTROLTYPE_ID, &str); 18] = [
    (UIA_EditControlTypeId, "Edit"),
    (UIA_DocumentControlTypeId, "Document"),
    (UIA_ComboBoxControlTypeId, "ComboBox"),
    (UIA_ButtonControlTypeId, "Button"),
    (UIA_CustomControlTypeId, "Custom"),
    (UIA_DataGridControlTypeId, "DataGrid"),
    (UIA_DataItemControlTypeId, "DataItem"),
    (UIA_GroupControlTypeId, "Group"),
    (UIA_HyperlinkControlTypeId, "Hyperlink"),
    (UIA_ListControlTypeId, "List"),
    (UIA_ListItemControlTypeId, "ListItem"),
    (UIA_MenuItemControlTypeId, "MenuItem"),
    (UIA_PaneControlTypeId, "Pane"),
    (UIA_TabItemControlTypeId, "TabItem"),
    (UIA_TableControlTypeId, "Table"),
    (UIA_TextControlTypeId, "Text"),
    (UIA_TreeItemControlTypeId, "TreeItem"),
    (UIA_WindowControlTypeId, "Window"),
];

/// The role for the log: a known control-type name as is, anything else
/// `{:?}`-quoted.
pub fn loggable_role(role: Option<&str>) -> String {
    match role {
        None => "<none>".to_owned(),
        Some(name) if CONTROL_TYPE_NAMES.iter().any(|(_, known)| *known == name) => name.to_owned(),
        Some(other) => format!("{other:?}"),
    }
}

/// What UI Automation says about the focused element.
struct Focused {
    control_type: UIA_CONTROLTYPE_ID,
    is_password: bool,
    /// The element belongs to the target's process.
    in_target: bool,
}

/// The focused element of `target`. `role: None` when it cannot be told
/// (no focused element, a timeout, an app without UI Automation support,
/// or the focus in another process, such as the app inside a UWP frame).
/// `secure_input` is true for a password field wherever the focus is: the
/// focus UI Automation reports is the system's, inside the window in
/// front, so a password field counts even when another process owns it.
pub fn focused_element(target: &Target) -> FocusInfo {
    let _apartment = ComApartment::enter();
    match ask_focused(target.pid) {
        Some(focused) if focused.in_target => FocusInfo {
            role: Some(element_role(focused.control_type, focused.is_password)),
            platform_role: Some(control_type_name(focused.control_type)),
            secure_input: focused.is_password,
        },
        other => FocusInfo {
            role: None,
            platform_role: None,
            secure_input: other.is_some_and(|focused| focused.is_password),
        },
    }
}

/// The focused element. Errors count as unknown.
fn ask_focused(pid: u32) -> Option<Focused> {
    // SAFETY: COM calls on this thread's apartment (see ComApartment);
    // every interface is released on drop.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        if let Ok(automation) = automation.cast::<IUIAutomation2>() {
            // A failure only leaves the longer default timeouts.
            let _connection = automation.SetConnectionTimeout(UIA_TIMEOUT_MS);
            let _transaction = automation.SetTransactionTimeout(UIA_TIMEOUT_MS);
        }
        let element = automation.GetFocusedElement().ok()?;
        let owner = element.CurrentProcessId().ok()?;
        Some(Focused {
            control_type: element.CurrentControlType().ok()?,
            is_password: element.CurrentIsPassword().ok()?.as_bool(),
            in_target: u32::try_from(owner).is_ok_and(|owner| owner == pid),
        })
    }
}

fn control_type_name(control_type: UIA_CONTROLTYPE_ID) -> String {
    CONTROL_TYPE_NAMES
        .iter()
        .find(|(id, _)| *id == control_type)
        .map_or_else(
            || control_type.0.to_string(),
            |(_, name)| (*name).to_owned(),
        )
}

/// Control type → OS-neutral role. An Edit is a text field (one line or
/// several: UI Automation does not say); a Document is a text area (rich
/// edit controls, Notepad on Windows 11, `contenteditable` in browsers).
fn element_role(control_type: UIA_CONTROLTYPE_ID, is_password: bool) -> ElementRole {
    if is_password {
        return ElementRole::SecureTextField;
    }
    [
        (UIA_EditControlTypeId, ElementRole::TextField),
        (UIA_DocumentControlTypeId, ElementRole::TextArea),
        (UIA_ComboBoxControlTypeId, ElementRole::ComboBox),
    ]
    .into_iter()
    .find(|(id, _)| *id == control_type)
    .map_or(ElementRole::Other, |(_, role)| role)
}

/// This thread's COM apartment for the duration of one call. Joins the
/// multithreaded apartment; a thread already in another apartment keeps
/// it (and is not uninitialised here).
struct ComApartment {
    entered: bool,
    /// Not `Send`: it must be dropped on the thread that entered.
    _this_thread: std::marker::PhantomData<*const ()>,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: plain initialisation; S_OK and S_FALSE both need a
        // matching CoUninitialize, a mode clash (an error) does not.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            entered: result.is_ok(),
            _this_thread: std::marker::PhantomData,
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: matches the successful CoInitializeEx above, on the
            // same thread (the value is not Send).
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_control_types_map_to_editable_roles() {
        assert_eq!(
            element_role(UIA_EditControlTypeId, false),
            ElementRole::TextField
        );
        assert_eq!(
            element_role(UIA_DocumentControlTypeId, false),
            ElementRole::TextArea
        );
        assert_eq!(
            element_role(UIA_ComboBoxControlTypeId, false),
            ElementRole::ComboBox
        );
    }

    #[test]
    fn a_password_field_is_a_secure_text_field_whatever_its_type() {
        for control_type in [UIA_EditControlTypeId, UIA_CustomControlTypeId] {
            assert_eq!(
                element_role(control_type, true),
                ElementRole::SecureTextField
            );
        }
    }

    #[test]
    fn other_control_types_map_to_other() {
        for control_type in [
            UIA_ButtonControlTypeId,
            UIA_PaneControlTypeId,
            UIA_WindowControlTypeId,
            UIA_ListControlTypeId,
            UIA_TextControlTypeId,
            UIA_CONTROLTYPE_ID(0),
        ] {
            assert_eq!(
                element_role(control_type, false),
                ElementRole::Other,
                "{control_type:?}"
            );
        }
    }

    #[test]
    fn only_known_names_reach_the_log_verbatim() {
        assert_eq!(control_type_name(UIA_EditControlTypeId), "Edit");
        assert_eq!(control_type_name(UIA_CONTROLTYPE_ID(50099)), "50099");
        assert_eq!(loggable_role(Some("Document")), "Document");
        assert_eq!(loggable_role(Some("50099")), "\"50099\"");
        assert_eq!(loggable_role(None), "<none>");
        assert_eq!(loggable_role(Some("Weird\nrole=x")), "\"Weird\\nrole=x\"");
    }
}
