//! The focused element of the target, through UI Automation. Only its
//! control type and whether it is a password field are read (never its
//! text), and translated to the OS-neutral [`ElementRole`] that
//! `crate::select_all` decides on. Runs on the flow's thread, in a COM
//! apartment of its own. Each UI Automation request gives up after 500 ms,
//! so a hung app does not block the flow; a lookup that gets no answer is
//! tried once more, both tries together aiming at about 1 s
//! ([`uia_retry`]).
//!
//! Editors that draw their own text (Sakura Editor reports a Pane,
//! LibreOffice a Window or Custom) are recognised by the caret: when the
//! target window's thread shows one, the element counts as a text area.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::apps::Target;
use super::com::ComApartment;
use super::uia_retry;
use super::winfocus::caret_in_soon;
use crate::log;
use crate::select_all::{ElementRole, FocusInfo};
use windows::core::{Interface, HRESULT};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, UIA_ButtonControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId, UIA_DataGridControlTypeId,
    UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
    UIA_GroupControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListControlTypeId,
    UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_TabItemControlTypeId, UIA_TableControlTypeId, UIA_TextControlTypeId,
    UIA_TreeItemControlTypeId, UIA_WindowControlTypeId, UIA_CONTROLTYPE_ID,
};

/// Milliseconds a UI Automation request may take (connection and
/// transaction) before it gives up.
const UIA_TIMEOUT_MS: u32 = 500;
/// Appended to the control-type name when the caret made it a text area.
const CARET_SUFFIX: &str = "+caret";
/// Appended when the program made it one ([`KNOWN_TEXT_AREAS`]).
const APP_SUFFIX: &str = "+app";
/// Programs (lowercased file name) whose text area UI Automation reports
/// as this control type, and whose Win32 caret is not always there to be
/// found: LibreOffice's documents are `Custom`.
const KNOWN_TEXT_AREAS: [(&str, UIA_CONTROLTYPE_ID); 1] =
    [("soffice.bin", UIA_CustomControlTypeId)];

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
/// Control types of editors that draw their own text: a caret in the
/// target window makes them a text area.
const CARET_CONTROL_TYPES: [UIA_CONTROLTYPE_ID; 4] = [
    UIA_PaneControlTypeId,
    UIA_WindowControlTypeId,
    UIA_CustomControlTypeId,
    UIA_GroupControlTypeId,
];

/// Whether the "no UIA timeouts" line was logged already (once per run).
static NO_TIMEOUTS_LOGGED: AtomicBool = AtomicBool::new(false);

/// The role for the log: a known control-type name (optionally with
/// `+caret`) as is, anything else `{:?}`-quoted.
pub fn loggable_role(role: Option<&str>) -> String {
    match role {
        None => "<none>".to_owned(),
        Some(name) if is_known_role(name) => name.to_owned(),
        Some(other) => format!("{other:?}"),
    }
}

fn is_known_role(name: &str) -> bool {
    let base = [CARET_SUFFIX, APP_SUFFIX]
        .into_iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    CONTROL_TYPE_NAMES.iter().any(|(_, known)| *known == base)
}

/// UI Automation could not tell whether the focus is a password field (no
/// automation object, no focused element, an error or a timeout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FocusUnknown;

/// The focused element of `target`. `role: None` when it cannot be told
/// (the query failed, an app without UI Automation support, or the focus
/// in another process). `secure_input` is true for a password field
/// wherever the focus is: the focus UI Automation reports is the system's,
/// inside the window in front, so a password field counts even when
/// another process owns it.
///
/// A failed query gives `role: None` and `secure_input: false` here.
/// That is safe only because `can_drive` is the gate: it uses [`query`],
/// refuses a failed query, and runs before any key is sent. `role: None`
/// makes the whole-field path send nothing.
pub fn focused_element(target: &Target) -> FocusInfo {
    query(target).unwrap_or(FocusInfo {
        role: None,
        platform_role: None,
        secure_input: false,
    })
}

/// The focused element, or [`FocusUnknown`] when whether it is a password
/// field could not be read.
pub(super) fn query(target: &Target) -> Result<FocusInfo, FocusUnknown> {
    let _apartment = ComApartment::multithreaded();
    let focused = ask_focused_with_retry()?;
    let in_target = focused.pid.is_some_and(|pid| target.owns_process(pid));
    let Some(control_type) = focused.control_type.filter(|_| in_target) else {
        return Ok(FocusInfo {
            role: None,
            platform_role: None,
            secure_input: focused.is_password,
        });
    };
    let role = element_role(control_type, focused.is_password);
    let mut name = control_type_name(control_type);
    let program = target.program_key.as_deref();
    let patient = is_known_text_area(program, control_type);
    let suffix = text_area_suffix(role, control_type, program, || {
        caret_in_soon(target.window(), patient)
    });
    let role = match suffix {
        Some(suffix) => {
            name.push_str(suffix);
            ElementRole::TextArea
        }
        None => role,
    };
    Ok(FocusInfo {
        role: Some(role),
        platform_role: Some(name),
        secure_input: focused.is_password,
    })
}

/// What UI Automation says about the focused element. Only `is_password`
/// must be read; the rest may be unknown.
struct Focused {
    is_password: bool,
    control_type: Option<UIA_CONTROLTYPE_ID>,
    pid: Option<u32>,
}

/// UI Automation with the 500 ms timeouts. The caller holds a
/// `ComApartment` for as long as it uses the object.
pub(super) fn automation() -> Result<IUIAutomation, FocusUnknown> {
    automation_with(UIA_TIMEOUT_MS)
        .map(|(automation, _)| automation)
        .map_err(|_| FocusUnknown)
}

/// UI Automation with connection and transaction timeouts of
/// `timeout_ms` each, and whether they were set. The caller holds a
/// `ComApartment`.
fn automation_with(timeout_ms: u32) -> Result<(IUIAutomation, bool), HRESULT> {
    // SAFETY: creating a COM object on this thread's apartment, which the
    // caller holds; released on drop, before it.
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| error.code())?;
    let timeouts_set = set_timeouts(&automation, timeout_ms);
    Ok((automation, timeouts_set))
}

/// [`ask_focused`], once more when it got no answer (see [`uia_retry`]);
/// a retry is logged in one line, times and error codes only.
fn ask_focused_with_retry() -> Result<Focused, FocusUnknown> {
    let start = Instant::now();
    let elapsed_ms = || u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
    let (result, retry) = uia_retry::ask(UIA_TIMEOUT_MS, ask_focused, elapsed_ms);
    if let Some(retry) = retry {
        log::line(&retry.log_line());
    }
    result.map_err(|_| FocusUnknown)
}

/// One lookup with `timeout_ms`. An error means no answer: whether the
/// focus is a password field was not read. It may be retried unless the
/// timeouts could not be set.
fn ask_focused(timeout_ms: u32) -> Result<Focused, uia_retry::NoAnswer> {
    let no_answer = |may_retry| {
        move |error: windows::core::Error| uia_retry::NoAnswer {
            code: error.code(),
            may_retry,
        }
    };
    let (automation, timeouts_set) =
        automation_with(timeout_ms).map_err(|code| uia_retry::NoAnswer {
            code,
            may_retry: true,
        })?;
    // SAFETY: COM calls on this thread's apartment (see `ComApartment`, which
    // the caller holds); every interface is released on drop, before it.
    unsafe {
        let element = automation
            .GetFocusedElement()
            .map_err(no_answer(timeouts_set))?;
        // Read first and on its own: without it nothing is decided.
        let is_password = element
            .CurrentIsPassword()
            .map_err(no_answer(timeouts_set))?
            .as_bool();
        Ok(Focused {
            is_password,
            control_type: element.CurrentControlType().ok(),
            pid: element
                .CurrentProcessId()
                .ok()
                .and_then(|pid| u32::try_from(pid).ok()),
        })
    }
}

/// Connection and transaction timeouts of `timeout_ms` each
/// (IUIAutomation2, which CUIAutomation8 offers). Without it the defaults
/// (connection 2 s, transaction 20 s) stay; that is logged once, and
/// false is returned.
fn set_timeouts(automation: &IUIAutomation, timeout_ms: u32) -> bool {
    match automation.cast::<IUIAutomation2>() {
        Ok(automation) => {
            // SAFETY: plain setters on a live interface. A failure only
            // leaves the default timeouts.
            let set = unsafe {
                automation
                    .SetConnectionTimeout(timeout_ms)
                    .and_then(|()| automation.SetTransactionTimeout(timeout_ms))
            };
            if set.is_err() {
                log_once("uia: setting the timeouts failed; default timeouts");
            }
            set.is_ok()
        }
        Err(_) => {
            log_once("uia: IUIAutomation2 unavailable; default timeouts");
            false
        }
    }
}

/// Logs message unless a timeout problem was logged already this run.
fn log_once(message: &str) {
    if !NO_TIMEOUTS_LOGGED.swap(true, Ordering::Relaxed) {
        log::line(message);
    }
}

/// Whether an element of `role` and `control_type` counts as a text area,
/// and why (the suffix for its platform role): the target shows a caret
/// (`has_caret`, asked only for a caret control type), or it is a known
/// program's text area ([`KNOWN_TEXT_AREAS`]). Never for a password field
/// or a role UI Automation already names (they are not `Other`).
fn text_area_suffix(
    role: ElementRole,
    control_type: UIA_CONTROLTYPE_ID,
    program: Option<&str>,
    has_caret: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if role != ElementRole::Other || !CARET_CONTROL_TYPES.contains(&control_type) {
        return None;
    }
    if has_caret() {
        return Some(CARET_SUFFIX);
    }
    is_known_text_area(program, control_type).then_some(APP_SUFFIX)
}

fn is_known_text_area(program: Option<&str>, control_type: UIA_CONTROLTYPE_ID) -> bool {
    program.is_some_and(|program| KNOWN_TEXT_AREAS.contains(&(program, control_type)))
}

pub(super) fn control_type_name(control_type: UIA_CONTROLTYPE_ID) -> String {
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
        assert_eq!(loggable_role(Some("Pane+caret")), "Pane+caret");
        assert_eq!(loggable_role(Some("50099")), "\"50099\"");
        assert_eq!(loggable_role(Some("x+caret")), "\"x+caret\"");
        assert_eq!(loggable_role(None), "<none>");
        assert_eq!(loggable_role(Some("Weird\nrole=x")), "\"Weird\\nrole=x\"");
    }

    #[test]
    fn the_retry_budget_is_two_lookup_timeouts() {
        assert_eq!(uia_retry::BUDGET_MS, 2 * UIA_TIMEOUT_MS);
    }

    fn unasked() -> bool {
        panic!("caret must not be asked")
    }

    #[test]
    fn a_caret_makes_a_pane_or_custom_element_a_text_area() {
        for control_type in CARET_CONTROL_TYPES {
            let other = ElementRole::Other;
            assert_eq!(
                text_area_suffix(other, control_type, None, || true),
                Some(CARET_SUFFIX)
            );
            assert_eq!(text_area_suffix(other, control_type, None, || false), None);
        }
    }

    #[test]
    fn writer_custom_is_a_text_area_without_a_caret() {
        let soffice = Some("soffice.bin");
        assert_eq!(
            text_area_suffix(ElementRole::Other, UIA_CustomControlTypeId, soffice, || {
                false
            }),
            Some(APP_SUFFIX)
        );
        // Not its panes (unless they show a caret), and not another
        // program's Custom element.
        assert_eq!(
            text_area_suffix(ElementRole::Other, UIA_PaneControlTypeId, soffice, || false),
            None
        );
        assert_eq!(
            text_area_suffix(ElementRole::Other, UIA_PaneControlTypeId, soffice, || true),
            Some(CARET_SUFFIX)
        );
        assert!(is_known_text_area(soffice, UIA_CustomControlTypeId));
        assert!(!is_known_text_area(None, UIA_CustomControlTypeId));
        assert_eq!(
            text_area_suffix(
                ElementRole::Other,
                UIA_CustomControlTypeId,
                Some("other.exe"),
                || false
            ),
            None
        );
    }

    #[test]
    fn no_text_area_for_other_types_a_password_field_or_a_known_role() {
        let soffice = Some("soffice.bin");
        for (role, control_type) in [
            (ElementRole::Other, UIA_ButtonControlTypeId),
            (ElementRole::SecureTextField, UIA_CustomControlTypeId),
            (ElementRole::TextField, UIA_EditControlTypeId),
        ] {
            assert_eq!(
                text_area_suffix(role, control_type, soffice, unasked),
                None,
                "{role:?}"
            );
        }
    }

    #[test]
    fn the_app_suffix_reaches_the_log_verbatim() {
        assert_eq!(loggable_role(Some("Custom+app")), "Custom+app");
        assert_eq!(loggable_role(Some("x+app")), "\"x+app\"");
    }
}
