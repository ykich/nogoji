//! Whether nogoji may drive a target, checked before the clipboard is
//! touched or a key is sent. Every doubt refuses: a check that cannot be
//! made counts as a refusal, never as a pass.

use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::OpenProcessToken;

use super::apps::{class_name, open_process, raw, Target};
use super::{focus, winfocus};

/// A `TOKEN_MANDATORY_LABEL` and its SID fit in this many bytes.
const LABEL_BUFFER_LEN: usize = 64;
/// The high integrity level: a program run as administrator. Refused even
/// when nogoji itself runs elevated.
const HIGH_INTEGRITY: u32 = 0x3000;
/// Top-level window classes of consoles and terminals: the classic
/// console host, Windows Terminal, PuTTY (and its forks), Tera Term and
/// mintty. The class stays when the program file is renamed.
const CONSOLE_CLASSES: [&str; 5] = [
    "ConsoleWindowClass",
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "PuTTY",
    "VTWin32",
    "mintty",
];

/// Programs that pass keys on to something nogoji cannot check, by
/// lowercased file name.
///
/// - Terminals: Ctrl+C without a selection stops the running program, and
///   a pasted line break runs a command.
/// - Remote desktops and virtual machines: the keys go to another
///   computer, where none of these checks apply.
///
/// The list is best effort: it knows common programs by their usual file
/// name, so a renamed copy or an unlisted program passes. The VS Code
/// integrated terminal cannot be told apart either: it is part of an
/// Electron window, like the editor.
const KEY_FORWARDING_PROGRAMS: [(&str, Forwarding); 41] = [
    ("cmd.exe", Forwarding::Terminal),
    ("powershell.exe", Forwarding::Terminal),
    ("pwsh.exe", Forwarding::Terminal),
    ("conhost.exe", Forwarding::Terminal),
    ("wsl.exe", Forwarding::Terminal),
    ("windowsterminal.exe", Forwarding::Terminal),
    ("openconsole.exe", Forwarding::Terminal),
    ("ttermpro.exe", Forwarding::Terminal),
    ("rlogin.exe", Forwarding::Terminal),
    ("termius.exe", Forwarding::Terminal),
    ("warp.exe", Forwarding::Terminal),
    ("mintty.exe", Forwarding::Terminal),
    ("conemu.exe", Forwarding::Terminal),
    ("conemu64.exe", Forwarding::Terminal),
    ("wezterm-gui.exe", Forwarding::Terminal),
    ("alacritty.exe", Forwarding::Terminal),
    ("putty.exe", Forwarding::Terminal),
    ("kitty.exe", Forwarding::Terminal),
    ("mobaxterm.exe", Forwarding::Terminal),
    ("tabby.exe", Forwarding::Terminal),
    ("hyper.exe", Forwarding::Terminal),
    ("ghostty.exe", Forwarding::Terminal),
    ("xshell.exe", Forwarding::Terminal),
    ("securecrt.exe", Forwarding::Terminal),
    ("mstsc.exe", Forwarding::Remote),
    ("msrdc.exe", Forwarding::Remote),
    ("rdcman.exe", Forwarding::Remote),
    ("mremoteng.exe", Forwarding::Remote),
    ("vmconnect.exe", Forwarding::Remote),
    ("vmware.exe", Forwarding::Remote),
    ("vmplayer.exe", Forwarding::Remote),
    ("virtualboxvm.exe", Forwarding::Remote),
    ("wfica32.exe", Forwarding::Remote),
    ("cdviewer.exe", Forwarding::Remote),
    ("teamviewer.exe", Forwarding::Remote),
    ("anydesk.exe", Forwarding::Remote),
    ("rustdesk.exe", Forwarding::Remote),
    ("parsecd.exe", Forwarding::Remote),
    ("vncviewer.exe", Forwarding::Remote),
    ("tvnviewer.exe", Forwarding::Remote),
    ("vmware-view.exe", Forwarding::Remote),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forwarding {
    Terminal,
    Remote,
}

/// Why one target cannot be driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {
    /// A console or terminal (Command Prompt, PowerShell, Windows
    /// Terminal, ...).
    Console,
    /// A remote desktop or virtual machine window.
    RemoteInput,
    /// The program's name could not be read, so it may be one of the
    /// above.
    ProgramUnknown,
    /// It runs as administrator (high integrity or above), or above
    /// nogoji's own level: Windows may drop the keys nogoji sends it.
    Elevated,
    /// Its integrity level could not be read, so it may be elevated.
    LevelUnknown,
    /// The focused element is a password field.
    PasswordField,
    /// Whether the focused element is a password field could not be read.
    FocusUnknown,
    /// After nogoji's Ctrl+C, another process than the target's wrote the
    /// clipboard (see `clipboard::read_text`): its content may not be the
    /// selection, and it stays as it is.
    OtherWriter,
}

impl TargetRefusal {
    /// The message for the window.
    pub fn message(self) -> &'static str {
        match self {
            Self::Console => {
                "コマンドプロンプトやターミナルでは修正しません（Ctrl+C で実行中の処理が止まることがあるため）。"
            }
            Self::RemoteInput => {
                "リモートデスクトップや仮想マシンの画面では修正しません（キー操作が別のパソコンに届くため）。"
            }
            Self::ProgramUnknown => {
                "どのアプリか確かめられなかったため、修正しませんでした。"
            }
            Self::Elevated => {
                "このアプリは管理者として動いているため、nogoji からは修正できません。"
            }
            Self::LevelUnknown => {
                "このアプリが管理者として動いているかどうか確かめられなかったため、修正しませんでした。"
            }
            Self::PasswordField => "パスワードなどを入力する欄では修正しません。",
            Self::FocusUnknown => {
                "入力欄がパスワード欄かどうか確かめられなかったため、修正しませんでした。"
            }
            Self::OtherWriter => {
                "ほかのアプリがクリップボードに書き込んだため、修正しませんでした。"
            }
        }
    }
}

/// Whether `target` can be driven: not a console, terminal, remote or
/// unknown program; not elevated; and no password field in focus (Ctrl+C
/// is never sent to one). Each check that cannot be made refuses.
pub fn can_drive(target: &Target) -> Result<(), TargetRefusal> {
    let class = class_name(target.window()).ok_or(TargetRefusal::ProgramUnknown)?;
    if CONSOLE_CLASSES.contains(&class.as_str()) {
        return Err(TargetRefusal::Console);
    }
    let program = target
        .program_key
        .as_deref()
        .ok_or(TargetRefusal::ProgramUnknown)?;
    if let Some(refusal) = forwarding_refusal(program) {
        return Err(refusal);
    }
    let ours = integrity_level(std::process::id()).ok_or(TargetRefusal::LevelUnknown)?;
    for pid in target.processes() {
        let theirs = integrity_level(pid).ok_or(TargetRefusal::LevelUnknown)?;
        if is_elevated(theirs, ours) {
            return Err(TargetRefusal::Elevated);
        }
    }
    password_check(target)
}

/// Both views of the focus must say "not a password field": UI
/// Automation's, and Win32's edit-control style (for programs without UI
/// Automation support, which report `IsPassword` false).
fn password_check(target: &Target) -> Result<(), TargetRefusal> {
    let focus = focus::query(target).map_err(|_| TargetRefusal::FocusUnknown)?;
    let edit_password = winfocus::password_edit_focused(target.window())
        .map_err(|_| TargetRefusal::FocusUnknown)?;
    if focus.secure_input || edit_password {
        return Err(TargetRefusal::PasswordField);
    }
    Ok(())
}

/// The refusal for a program that passes keys on, if `program` (a
/// lowercased file name) is one.
fn forwarding_refusal(program: &str) -> Option<TargetRefusal> {
    KEY_FORWARDING_PROGRAMS
        .iter()
        .find(|(name, _)| *name == program)
        .map(|(_, kind)| match kind {
            Forwarding::Terminal => TargetRefusal::Console,
            Forwarding::Remote => TargetRefusal::RemoteInput,
        })
}

fn is_elevated(theirs: u32, ours: u32) -> bool {
    theirs >= HIGH_INTEGRITY || theirs > ours
}

/// nogoji itself runs as administrator (high integrity or above). A level
/// that cannot be read counts as elevated.
pub(super) fn this_process_is_elevated() -> bool {
    integrity_level(std::process::id()).is_none_or(|level| level >= HIGH_INTEGRITY)
}

/// The integrity level of `pid` (the last sub-authority of its token's
/// mandatory label: 0x2000 medium, 0x3000 high, ...).
fn integrity_level(pid: u32) -> Option<u32> {
    let process = open_process(pid)?;
    let mut token = HANDLE::default();
    // SAFETY: `token` is a valid out-pointer; on success it is owned below.
    unsafe { OpenProcessToken(raw(&process), TOKEN_QUERY, &raw mut token) }.ok()?;
    // SAFETY: a fresh, open handle that nothing else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0 as RawHandle) };
    // u64s: aligned for TOKEN_MANDATORY_LABEL.
    let mut buffer = [0u64; LABEL_BUFFER_LEN / 8];
    let mut len = 0u32;
    // SAFETY: the buffer is writable for its size in bytes.
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            LABEL_BUFFER_LEN as u32,
            &raw mut len,
        )
    }
    .ok()?;
    // SAFETY: on success the buffer starts with a TOKEN_MANDATORY_LABEL
    // whose SID points into the same buffer, which is still alive.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        let last = u32::from(count.checked_sub(1)?);
        Some(*GetSidSubAuthority(sid, last))
    }
}

#[cfg(test)]
mod tests {
    use super::super::apps::target_for_test;
    use super::*;

    #[test]
    fn terminals_and_remote_windows_are_refused_by_name() {
        assert_eq!(
            forwarding_refusal("mintty.exe"),
            Some(TargetRefusal::Console)
        );
        assert_eq!(
            forwarding_refusal("windowsterminal.exe"),
            Some(TargetRefusal::Console)
        );
        assert_eq!(
            forwarding_refusal("mstsc.exe"),
            Some(TargetRefusal::RemoteInput)
        );
        assert_eq!(
            forwarding_refusal("virtualboxvm.exe"),
            Some(TargetRefusal::RemoteInput)
        );
        assert_eq!(forwarding_refusal("notepad.exe"), None);
        assert_eq!(forwarding_refusal("code.exe"), None);
    }

    #[test]
    fn every_listed_name_is_lowercase_and_an_exe() {
        for (name, _) in KEY_FORWARDING_PROGRAMS {
            assert_eq!(name, name.to_lowercase(), "{name}");
            assert!(name.ends_with(".exe"), "{name}");
        }
    }

    #[test]
    fn a_target_whose_name_is_unknown_is_refused() {
        let unknown = target_for_test(std::process::id(), std::process::id(), None);
        assert_eq!(can_drive(&unknown), Err(TargetRefusal::ProgramUnknown));
    }

    #[test]
    fn high_integrity_is_refused_even_from_an_elevated_nogoji() {
        assert!(is_elevated(0x3000, 0x3000));
        assert!(is_elevated(0x4000, 0x4000));
        assert!(is_elevated(0x3000, 0x2000));
        assert!(!is_elevated(0x2000, 0x2000));
        assert!(!is_elevated(0x1000, 0x2000));
    }

    #[test]
    fn this_process_has_a_readable_integrity_level() {
        let level = integrity_level(std::process::id()).expect("own level");
        assert!(level >= 0x2000, "{level:#x}");
    }

    #[test]
    fn every_refusal_has_a_message() {
        for refusal in [
            TargetRefusal::Console,
            TargetRefusal::RemoteInput,
            TargetRefusal::ProgramUnknown,
            TargetRefusal::Elevated,
            TargetRefusal::LevelUnknown,
            TargetRefusal::PasswordField,
            TargetRefusal::FocusUnknown,
            TargetRefusal::OtherWriter,
        ] {
            assert!(!refusal.message().is_empty(), "{refusal:?}");
        }
        assert_eq!(
            TargetRefusal::OtherWriter.message(),
            "ほかのアプリがクリップボードに書き込んだため、修正しませんでした。"
        );
    }
}
