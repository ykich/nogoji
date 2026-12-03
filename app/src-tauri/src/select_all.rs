//! 「何も選んでいないときは、入力欄の全文を修正する」: what to do when Cmd+C
//! found no selection. Pure and OS-independent: the facts about the
//! focused element come from the OS layer (`platform::os::focused_element`,
//! macOS Accessibility; later UI Automation on Windows), already translated
//! to [`ElementRole`]; the decision is made here.
//!
//! Cmd+A only makes sense in a text field: elsewhere it selects the whole
//! page or the whole list. So it is sent only when the focused element is
//! known to be editable.

/// Longest text taken with Cmd+A; longer is restored and not proofread.
pub const MAX_SELECT_ALL_CHARS: usize = 5_000;

/// Whether Cmd+A is sent when the focused element cannot be identified
/// (e.g. an Electron app that does not expose its accessibility tree).
/// Pending the lead's decision; until then: do not send.
pub const SEND_WHEN_UNKNOWN: bool = false;

/// What kind of element has the keyboard focus, in OS-neutral terms. The
/// OS layer maps its own vocabulary (AXRole, UIA ControlType) onto this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementRole {
    /// A one-line text field (incl. search fields, web `<input>`).
    TextField,
    /// A multi-line text area (incl. web `<textarea>`, `contenteditable`).
    TextArea,
    /// An editable combo box.
    ComboBox,
    /// A password field: never selected and copied.
    SecureTextField,
    /// Anything else (a page, a button, a list, …).
    Other,
}

/// What the OS said about the focused element. `role: None` means it could
/// not be asked (no element, an error, a timeout, no accessibility tree).
/// `platform_role` is the OS's own name, for the log only.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusInfo {
    pub role: Option<ElementRole>,
    pub platform_role: Option<String>,
    /// The OS says a password is being typed somewhere (macOS: secure
    /// event input). Then nothing is selected, whatever has the focus.
    pub secure_input: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKind {
    Editable,
    NotEditable,
    /// A password field, or secure input is on.
    Secret,
    Unknown,
}

pub fn classify_focus(focus: &FocusInfo) -> FocusKind {
    if focus.secure_input {
        return FocusKind::Secret;
    }
    match focus.role {
        None => FocusKind::Unknown,
        Some(ElementRole::SecureTextField) => FocusKind::Secret,
        Some(ElementRole::TextField | ElementRole::TextArea | ElementRole::ComboBox) => {
            FocusKind::Editable
        }
        Some(ElementRole::Other) => FocusKind::NotEditable,
    }
}

/// What to do after Cmd+C found no selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyAction {
    /// The option is off: nothing happens (as before).
    NoSelection,
    /// Send Cmd+A, then Cmd+C.
    SelectAll,
    /// Refuse, and say why.
    Refuse(Refusal),
}

/// Why the whole field was not taken. Each has a message for the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotEditable,
    Unknown,
    /// A password field (or secure input): its text is never taken.
    Secret,
    /// Cmd+A then Cmd+C gave nothing: the field is empty.
    Empty,
    TooLong {
        chars: usize,
    },
}

impl Refusal {
    pub fn message(self) -> String {
        match self {
            Self::NotEditable => {
                "入力欄が見つかりませんでした。入力欄をクリックするか、修正したい文章を選んでから、もう一度押してください。"
                    .to_owned()
            }
            Self::Unknown => {
                "入力欄かどうか確かめられなかったため、全文の選択はしませんでした。修正したい文章を選んでから、もう一度押してください。"
                    .to_owned()
            }
            Self::Secret => {
                "パスワードなどを入力する欄では、全文の選択はしません。".to_owned()
            }
            Self::Empty => "入力欄が空でした。".to_owned(),
            Self::TooLong { chars } => format!(
                "入力欄の文章が長すぎるため修正しませんでした（{chars} 字。{MAX_SELECT_ALL_CHARS} 字まで）。修正したい部分を選んでから、もう一度押してください。"
            ),
        }
    }
}

pub fn after_no_selection(enabled: bool, focus: FocusKind) -> EmptyAction {
    if !enabled {
        return EmptyAction::NoSelection;
    }
    match focus {
        FocusKind::Editable => EmptyAction::SelectAll,
        FocusKind::NotEditable => EmptyAction::Refuse(Refusal::NotEditable),
        FocusKind::Secret => EmptyAction::Refuse(Refusal::Secret),
        FocusKind::Unknown if SEND_WHEN_UNKNOWN => EmptyAction::SelectAll,
        FocusKind::Unknown => EmptyAction::Refuse(Refusal::Unknown),
    }
}

/// Whether the whole-field selection must be undone (→ key) when the flow
/// ends: it was made by nogoji and the text was not pasted over it.
pub fn needs_deselect(selected_all: bool, pasted: bool) -> bool {
    selected_all && !pasted
}

/// `Err` when the field's text is over [`MAX_SELECT_ALL_CHARS`].
pub fn check_length(chars: usize) -> Result<(), Refusal> {
    if chars > MAX_SELECT_ALL_CHARS {
        return Err(Refusal::TooLong { chars });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus(role: Option<ElementRole>) -> FocusInfo {
        FocusInfo {
            role,
            platform_role: None,
            secure_input: false,
        }
    }

    #[test]
    fn text_fields_text_areas_and_combo_boxes_are_editable() {
        for role in [
            ElementRole::TextField,
            ElementRole::TextArea,
            ElementRole::ComboBox,
        ] {
            assert_eq!(
                classify_focus(&focus(Some(role))),
                FocusKind::Editable,
                "{role:?}"
            );
        }
    }

    #[test]
    fn other_elements_are_not_editable() {
        assert_eq!(
            classify_focus(&focus(Some(ElementRole::Other))),
            FocusKind::NotEditable
        );
    }

    #[test]
    fn no_answer_is_unknown() {
        assert_eq!(classify_focus(&focus(None)), FocusKind::Unknown);
    }

    #[test]
    fn a_password_field_is_refused() {
        let info = focus(Some(ElementRole::SecureTextField));
        assert_eq!(classify_focus(&info), FocusKind::Secret);
        assert_eq!(
            after_no_selection(true, FocusKind::Secret),
            EmptyAction::Refuse(Refusal::Secret)
        );
    }

    #[test]
    fn secure_input_refuses_even_a_plain_text_field() {
        let info = FocusInfo {
            role: Some(ElementRole::TextArea),
            platform_role: None,
            secure_input: true,
        };
        assert_eq!(classify_focus(&info), FocusKind::Secret);
    }

    #[test]
    fn the_selection_is_undone_unless_the_text_was_pasted() {
        assert!(needs_deselect(true, false));
        assert!(!needs_deselect(true, true));
        assert!(!needs_deselect(false, false));
        assert!(!needs_deselect(false, true));
    }

    #[test]
    fn the_platform_name_does_not_affect_the_decision() {
        let named = FocusInfo {
            role: Some(ElementRole::Other),
            platform_role: Some("AXTextArea".to_owned()),
            secure_input: false,
        };
        assert_eq!(classify_focus(&named), FocusKind::NotEditable);
    }

    #[test]
    fn with_the_option_off_nothing_changes() {
        for kind in [
            FocusKind::Editable,
            FocusKind::NotEditable,
            FocusKind::Unknown,
        ] {
            assert_eq!(after_no_selection(false, kind), EmptyAction::NoSelection);
        }
    }

    #[test]
    fn with_the_option_on_only_an_editable_field_is_selected() {
        assert_eq!(
            after_no_selection(true, FocusKind::Editable),
            EmptyAction::SelectAll
        );
        assert_eq!(
            after_no_selection(true, FocusKind::NotEditable),
            EmptyAction::Refuse(Refusal::NotEditable)
        );
    }

    #[test]
    fn an_unknown_focus_follows_the_pending_decision() {
        let expected = if SEND_WHEN_UNKNOWN {
            EmptyAction::SelectAll
        } else {
            EmptyAction::Refuse(Refusal::Unknown)
        };
        assert_eq!(after_no_selection(true, FocusKind::Unknown), expected);
        const { assert!(!SEND_WHEN_UNKNOWN, "until the lead decides: do not send") };
    }

    /// The romaji judge skips texts over its own limit; both limits are one
    /// number, so any text Cmd+A takes is judged.
    #[test]
    fn the_judge_limit_is_the_select_all_limit() {
        assert_eq!(
            MAX_SELECT_ALL_CHARS,
            nogoji_model::romaji_full::judge::MAX_JUDGE_CHARS
        );
    }

    #[test]
    fn the_length_limit_is_inclusive() {
        assert_eq!(check_length(MAX_SELECT_ALL_CHARS), Ok(()));
        assert_eq!(
            check_length(MAX_SELECT_ALL_CHARS + 1),
            Err(Refusal::TooLong {
                chars: MAX_SELECT_ALL_CHARS + 1
            })
        );
    }

    #[test]
    fn every_refusal_explains_itself_in_japanese() {
        assert!(Refusal::NotEditable
            .message()
            .contains("入力欄が見つかりませんでした"));
        assert!(Refusal::Unknown.message().contains("確かめられなかった"));
        assert!(Refusal::Secret.message().contains("パスワード"));
        assert!(Refusal::Empty.message().contains("空"));
        let too_long = Refusal::TooLong { chars: 6_000 }.message();
        assert!(
            too_long.contains("6000") && too_long.contains("5000"),
            "{too_long}"
        );
    }
}
