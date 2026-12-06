//! What the model worker is doing, and what that means for a flow and for
//! the tray. Pure: no threads, no models.

use std::path::Path;

use nogoji_model::files::InvalidFileReason;
use nogoji_model::LoadError;
use serde::Serialize;

use crate::quit::WorkerActivity;

const BYTES_PER_GIB: f64 = 1_073_741_824.0;

pub const LABEL_LOADING: &str = "モデルを読み込んでいます…";
pub const LABEL_READY: &str = "準備できました";
pub const LABEL_FAILED: &str = "モデルを読み込めませんでした";
pub const LABEL_STOPPED: &str = "終了しています…";
pub const LABEL_DEMO: &str = "仮の処理で動いています（モデルなし）";
pub const LABEL_BROKEN: &str = "内部エラーが起きました（nogoji を再起動してください）";
pub const LABEL_MISSING: &str = "モデルがまだありません";
/// The messages that name where the tray icon is, per OS.
struct TrayMessages {
    missing: &'static str,
    broken: &'static str,
}

#[cfg(any(target_os = "macos", test))]
const MACOS_MESSAGES: TrayMessages = TrayMessages {
    missing: "モデルがまだありません。メニューバーのアイコン > 「モデルをダウンロード…」から入れてください。",
    broken: "内部エラーが起きました。nogoji を再起動してください（メニューバーのアイコン > 終了 のあと、もう一度起動）。",
};

/// Windows: the icon sits in the notification area of the taskbar.
#[cfg(any(windows, test))]
const WINDOWS_MESSAGES: TrayMessages = TrayMessages {
    missing: "モデルがまだありません。タスクバーの右下（通知領域）の nogoji のアイコン > 「モデルをダウンロード…」から入れてください。",
    broken: "内部エラーが起きました。nogoji を再起動してください（タスクバーの右下の nogoji のアイコン > 終了 のあと、もう一度起動）。",
};

#[cfg(target_os = "macos")]
const THIS_OS_MESSAGES: TrayMessages = MACOS_MESSAGES;
#[cfg(windows)]
const THIS_OS_MESSAGES: TrayMessages = WINDOWS_MESSAGES;

/// Shown if a flow ever reaches the worker before the first-run download
/// (the hotkey opens the first-run window instead).
pub const MESSAGE_MISSING: &str = THIS_OS_MESSAGES.missing;
/// Shown in the window after an internal error (and for every later press).
pub const MESSAGE_BROKEN: &str = THIS_OS_MESSAGES.broken;

/// Serialized for the first-run window: `{"kind": "failed", "message": "…"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EngineStatus {
    /// The model files are not downloaded yet; no worker runs. The first-run
    /// download starts it (`onboarding`).
    Missing,
    /// Loading the dictionary and models (cannot be interrupted).
    Loading,
    Ready,
    /// Loading failed; `message` is the Japanese reason shown to the user.
    Failed {
        message: String,
    },
    /// A model call panicked; the models were dropped (they may be in a
    /// broken state) and are not reloaded until nogoji restarts.
    Broken,
    /// The worker thread has ended (after a quit).
    Stopped,
}

/// The status after a panic inside the models, whatever it was before.
pub fn after_panic(status: &EngineStatus) -> EngineStatus {
    match status {
        EngineStatus::Stopped => EngineStatus::Stopped,
        EngineStatus::Missing => EngineStatus::Missing,
        _ => EngineStatus::Broken,
    }
}

/// What a quit has to wait for. `None`: no models are held, nothing to wait for.
pub fn worker_activity(status: &EngineStatus, busy: bool) -> Option<WorkerActivity> {
    match status {
        EngineStatus::Loading => Some(WorkerActivity::Loading),
        EngineStatus::Ready if busy => Some(WorkerActivity::Busy),
        EngineStatus::Ready => Some(WorkerActivity::Idle),
        EngineStatus::Missing
        | EngineStatus::Failed { .. }
        | EngineStatus::Broken
        | EngineStatus::Stopped => None,
    }
}

/// What a flow does with a job, given the worker's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobPlan {
    /// Queue it; the window shows 「修正しています…」.
    Run,
    /// Queue it; the window shows 「準備しています…」 until the worker starts it.
    WaitForLoad,
    /// Do not copy anything; show this reason instead.
    Unavailable(String),
}

pub fn plan_job(status: &EngineStatus) -> JobPlan {
    match status {
        EngineStatus::Ready => JobPlan::Run,
        EngineStatus::Loading => JobPlan::WaitForLoad,
        EngineStatus::Missing => JobPlan::Unavailable(MESSAGE_MISSING.to_owned()),
        EngineStatus::Failed { message } => JobPlan::Unavailable(message.clone()),
        EngineStatus::Broken => JobPlan::Unavailable(MESSAGE_BROKEN.to_owned()),
        EngineStatus::Stopped => JobPlan::Unavailable(MESSAGE_STOPPED.to_owned()),
    }
}

/// Text of the (disabled) status item in the tray menu.
pub fn tray_label(status: &EngineStatus, demo: bool) -> &'static str {
    match status {
        EngineStatus::Ready if demo => LABEL_DEMO,
        EngineStatus::Ready => LABEL_READY,
        EngineStatus::Loading => LABEL_LOADING,
        EngineStatus::Missing => LABEL_MISSING,
        EngineStatus::Failed { .. } => LABEL_FAILED,
        EngineStatus::Broken => LABEL_BROKEN,
        EngineStatus::Stopped => LABEL_STOPPED,
    }
}

/// The reason line of the load-failure message, in Japanese. Names the
/// file and the path; never contains user text (none is involved in a load).
pub fn load_reason(error: &LoadError) -> String {
    match error {
        LoadError::MissingFile { what, path } => format!("{what}が見つかりません: {path}"),
        LoadError::InvalidModelFile { kind, path, reason } => {
            format!("{}: {path}", invalid_file(kind.as_str(), reason))
        }
        LoadError::Dictionary(source) => format!("Sudachi の辞書を開けませんでした（{source}）"),
        LoadError::Model { what, source } => format!("{what}を読み込めませんでした（{source}）"),
        LoadError::InvalidConfig(detail) => format!("モデルの設定が正しくありません（{detail}）"),
        LoadError::WarmUp(source) => {
            format!("読み込んだ直後の試運転に失敗しました（{source}）")
        }
    }
}

fn invalid_file(what: &str, reason: &InvalidFileReason) -> String {
    match reason {
        InvalidFileReason::NotARegularFile => {
            format!("{what}が普通のファイルではありません（フォルダなど）")
        }
        InvalidFileReason::TooLarge { bytes, limit } => format!(
            "{what}が大きすぎます（{}。{} まで）",
            gib(*bytes),
            gib(*limit)
        ),
        InvalidFileReason::NotGguf => {
            format!("{what}が GGUF の形式ではありません（壊れているか、別の種類のファイルです）")
        }
        InvalidFileReason::Unreadable(detail) => format!("{what}を読めません（{detail}）"),
    }
}

/// `5368709120` -> `5.0 GiB`.
fn gib(bytes: u64) -> String {
    // Display only: precision loss above 2^53 bytes does not matter.
    #[allow(clippy::cast_precision_loss)]
    let value = bytes as f64 / BYTES_PER_GIB;
    format!("{value:.1} GiB")
}

/// One required file and what it is, for the load-failure message.
pub struct RequiredFile<'a> {
    pub what: &'a str,
    pub path: &'a Path,
    pub exists: bool,
}

/// What the last sentence of the load-failure message asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    /// Put the files in place, or point config.toml at them.
    PlaceFiles,
    /// The reason already says what to change (Q133: the models must move,
    /// or a drive setting must change); only restart after it.
    AsTheReasonSays,
}

/// The Japanese message for a failed load: the reason, then every expected
/// path (missing ones marked), then `next`.
pub fn load_failure_message(
    reason: &str,
    files: &[RequiredFile<'_>],
    config_file: &Path,
    next: NextStep,
) -> String {
    let listed: Vec<String> = files
        .iter()
        .map(|file| {
            let mark = if file.exists {
                ""
            } else {
                "（ありません）"
            };
            format!("・{}: {}{mark}", file.what, file.path.display())
        })
        .collect();
    let config_file = config_file.display();
    let next = match next {
        NextStep::PlaceFiles => format!(
            "ファイルを置くか、{config_file} の zenz_model / q_model / sudachi_dict を修正してから、nogoji を起動し直してください。"
        ),
        NextStep::AsTheReasonSays => {
            format!("直したら、nogoji を起動し直してください（設定ファイル: {config_file}）。")
        }
    };
    format!(
        "モデルを読み込めなかったため、文章を修正できません。\n\n\
         {reason}\n\n\
         必要なファイル:\n{}\n\n\
         {next}",
        listed.join("\n"),
    )
}

/// Shown in the window when the hotkey is pressed while the worker has stopped.
pub const MESSAGE_STOPPED: &str = "nogoji を終了しています。";

#[cfg(test)]
mod tests {
    use super::*;
    use nogoji_model::files::FileKind;

    fn failed() -> EngineStatus {
        EngineStatus::Failed {
            message: "理由".to_owned(),
        }
    }

    #[test]
    fn a_ready_worker_runs_the_job() {
        assert_eq!(plan_job(&EngineStatus::Ready), JobPlan::Run);
    }

    #[test]
    fn a_loading_worker_queues_the_job_behind_the_load() {
        assert_eq!(plan_job(&EngineStatus::Loading), JobPlan::WaitForLoad);
    }

    #[test]
    fn a_failed_worker_gives_the_reason_instead() {
        assert_eq!(plan_job(&failed()), JobPlan::Unavailable("理由".to_owned()));
        assert_eq!(
            plan_job(&EngineStatus::Stopped),
            JobPlan::Unavailable(MESSAGE_STOPPED.to_owned())
        );
    }

    #[test]
    fn a_panic_breaks_the_worker_for_good() {
        for status in [EngineStatus::Ready, EngineStatus::Loading, failed()] {
            assert_eq!(after_panic(&status), EngineStatus::Broken);
        }
        assert_eq!(after_panic(&EngineStatus::Stopped), EngineStatus::Stopped);
    }

    #[test]
    fn a_broken_worker_explains_restarting() {
        assert_eq!(
            plan_job(&EngineStatus::Broken),
            JobPlan::Unavailable(MESSAGE_BROKEN.to_owned())
        );
        assert_eq!(tray_label(&EngineStatus::Broken, false), LABEL_BROKEN);
        assert!(MESSAGE_BROKEN.contains("再起動"));
    }

    #[test]
    fn quit_waits_only_for_a_worker_that_holds_models() {
        assert_eq!(
            worker_activity(&EngineStatus::Loading, false),
            Some(WorkerActivity::Loading)
        );
        assert_eq!(
            worker_activity(&EngineStatus::Ready, true),
            Some(WorkerActivity::Busy)
        );
        assert_eq!(
            worker_activity(&EngineStatus::Ready, false),
            Some(WorkerActivity::Idle)
        );
        for status in [failed(), EngineStatus::Broken, EngineStatus::Stopped] {
            assert_eq!(worker_activity(&status, false), None, "{status:?}");
        }
    }

    #[test]
    fn without_the_downloaded_files_nothing_waits_and_the_hotkey_is_told_why() {
        let missing = EngineStatus::Missing;
        assert_eq!(worker_activity(&missing, false), None);
        assert_eq!(
            plan_job(&missing),
            JobPlan::Unavailable(MESSAGE_MISSING.to_owned())
        );
        assert_eq!(tray_label(&missing, false), LABEL_MISSING);
        assert_eq!(after_panic(&missing), EngineStatus::Missing);
    }

    #[test]
    fn the_status_serializes_with_a_kind_tag_for_the_window() {
        let json = |status: &EngineStatus| serde_json::to_value(status).expect("json");
        assert_eq!(
            json(&EngineStatus::Missing),
            serde_json::json!({"kind": "missing"})
        );
        assert_eq!(
            json(&failed()),
            serde_json::json!({"kind": "failed", "message": "理由"})
        );
    }

    #[test]
    fn tray_labels_follow_the_status() {
        assert_eq!(tray_label(&EngineStatus::Loading, false), LABEL_LOADING);
        assert_eq!(tray_label(&EngineStatus::Ready, false), LABEL_READY);
        assert_eq!(tray_label(&failed(), false), LABEL_FAILED);
        assert_eq!(tray_label(&EngineStatus::Stopped, false), LABEL_STOPPED);
        assert_eq!(tray_label(&EngineStatus::Ready, true), LABEL_DEMO);
    }

    fn invalid(kind: FileKind, reason: InvalidFileReason) -> LoadError {
        LoadError::InvalidModelFile {
            kind,
            path: "/m/file".to_owned(),
            reason,
        }
    }

    #[test]
    fn a_missing_file_names_it_and_its_path() {
        let error = LoadError::MissingFile {
            what: "Sudachi の辞書",
            path: "/m/system.dic".to_owned(),
        };
        assert_eq!(
            load_reason(&error),
            "Sudachi の辞書が見つかりません: /m/system.dic"
        );
    }

    #[test]
    fn a_file_that_is_not_gguf_says_so() {
        assert_eq!(
            load_reason(&invalid(FileKind::ZenzModel, InvalidFileReason::NotGguf)),
            "zenz のモデルが GGUF の形式ではありません（壊れているか、別の種類のファイルです）: /m/file"
        );
    }

    #[test]
    fn a_file_that_is_too_large_gives_the_size_and_the_limit_in_gib() {
        let reason = InvalidFileReason::TooLarge {
            bytes: 5 << 30,
            limit: 4 << 30,
        };
        assert_eq!(
            load_reason(&invalid(FileKind::QModel, reason)),
            "方式Q のモデルが大きすぎます（5.0 GiB。4.0 GiB まで）: /m/file"
        );
    }

    #[test]
    fn not_a_regular_file_and_unreadable_are_explained() {
        assert_eq!(
            load_reason(&invalid(
                FileKind::SudachiDictionary,
                InvalidFileReason::NotARegularFile
            )),
            "Sudachi の辞書が普通のファイルではありません（フォルダなど）: /m/file"
        );
        assert_eq!(
            load_reason(&invalid(
                FileKind::ZenzModel,
                InvalidFileReason::Unreadable("Permission denied".to_owned())
            )),
            "zenz のモデルを読めません（Permission denied）: /m/file"
        );
    }

    #[test]
    fn load_failure_lists_every_expected_path_and_marks_missing_ones() {
        let zenz = Path::new("/m/zenz.gguf");
        let dict = Path::new("/m/system.dic");
        let message = load_failure_message(
            "ファイルが見つからない",
            &[
                RequiredFile {
                    what: "zenz のモデル",
                    path: zenz,
                    exists: true,
                },
                RequiredFile {
                    what: "Sudachi の辞書",
                    path: dict,
                    exists: false,
                },
            ],
            Path::new("/d/config.toml"),
            NextStep::PlaceFiles,
        );
        assert!(message.contains("ファイルが見つからない"));
        assert!(message.contains("zenz のモデル: /m/zenz.gguf"));
        assert!(message.contains("Sudachi の辞書: /m/system.dic（ありません）"));
        assert!(!message.contains("/m/zenz.gguf（ありません）"));
        assert!(message.ends_with(
            "ファイルを置くか、/d/config.toml の zenz_model / q_model / sudachi_dict を修正してから、nogoji を起動し直してください。"
        ));
    }

    /// Q133: when the reason says what to change, the last sentence does
    /// not ask for something else.
    #[test]
    fn a_refused_folder_ends_with_restarting_only() {
        let message = load_failure_message(
            "別の場所にモデルを置いてください。",
            &[],
            Path::new("/d/config.toml"),
            NextStep::AsTheReasonSays,
        );
        assert!(message.ends_with(
            "直したら、nogoji を起動し直してください（設定ファイル: /d/config.toml）。"
        ));
        assert!(!message.contains("ファイルを置くか"));
    }

    #[test]
    fn the_macos_messages_name_the_menu_bar() {
        assert_eq!(
            MACOS_MESSAGES.missing,
            "モデルがまだありません。メニューバーのアイコン > 「モデルをダウンロード…」から入れてください。"
        );
        assert_eq!(
            MACOS_MESSAGES.broken,
            "内部エラーが起きました。nogoji を再起動してください（メニューバーのアイコン > 終了 のあと、もう一度起動）。"
        );
    }

    #[test]
    fn the_windows_messages_name_the_taskbar() {
        for message in [WINDOWS_MESSAGES.missing, WINDOWS_MESSAGES.broken] {
            assert!(message.contains("タスクバーの右下"), "{message}");
            assert!(!message.contains("メニューバー"), "{message}");
        }
        assert!(WINDOWS_MESSAGES.missing.contains("（通知領域）"));
        assert!(WINDOWS_MESSAGES.broken.contains("再起動"));
    }
}
