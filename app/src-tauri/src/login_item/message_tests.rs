//! The message wording, on both OSes (the other cases in `tests` name
//! macOS locations and run only there).

use super::*;

#[test]
fn the_macos_messages_say_login() {
    assert_eq!(
        read_failed(MACOS_WHEN, "e"),
        "ログイン時に起動するかどうかを読み取れませんでした。\ne"
    );
    assert_eq!(
        not_set(MACOS_WHEN, Some("e")),
        "ログイン時の起動を設定できませんでした。元の設定のままです。\ne"
    );
    assert_eq!(
        not_set(MACOS_WHEN, None),
        "ログイン時の起動を設定できませんでした。元の設定のままです。"
    );
    assert_eq!(
        not_confirmed(MACOS_WHEN, "e"),
        "ログイン時の起動を設定しましたが、確かめられませんでした。\ne"
    );
}

#[test]
fn the_windows_messages_say_sign_in() {
    assert_eq!(
        read_failed(WINDOWS_WHEN, "e"),
        "サインイン時に起動するかどうかを読み取れませんでした。\ne"
    );
    assert_eq!(
        not_set(WINDOWS_WHEN, None),
        "サインイン時の起動を設定できませんでした。元の設定のままです。"
    );
    assert_eq!(
        not_confirmed(WINDOWS_WHEN, "e"),
        "サインイン時の起動を設定しましたが、確かめられませんでした。\ne"
    );
}
