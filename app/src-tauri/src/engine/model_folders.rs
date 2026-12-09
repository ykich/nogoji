//! Before the models are read: nobody else may change a model file, or
//! rename or replace a folder that holds one or a folder above it (Q133).
//! Someone who could might put a fake model of the same size where nogoji
//! looks. Checked at every load, so it also covers models that v0.3.0
//! downloaded and files the user placed outside `models_dir`.

use std::io;
use std::path::Path;

use nogoji_model::ProofreaderConfig;

use crate::log;
use crate::platform::ChainCheck;

/// The reason line when a file or folder could be replaced. The
/// load-failure message then only asks to restart (`NextStep`).
pub(super) const REASON_REPLACEABLE: &str = "モデルのファイルか、そのフォルダか、その上のフォルダを、ほかのユーザーが置き換えられるため、モデルを読み込みませんでした。ほかのユーザーの書き込みの権利を外す（例: chmod go-w）か、別の場所にモデルを置いてください（models_dir や各モデルのパス）。";
/// The reason line when a file or folder is in a cloud sync root
/// (Windows: OneDrive and the like; the download says the same, in
/// `onboarding-messages.ts`).
pub(super) const REASON_SYNCED: &str = "models_dir が OneDrive などの同期フォルダの中にあるため、使えません。同期されないフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。";
/// The reason line when the drive ignores ownership (the download says the
/// same, in `onboarding-messages.ts`).
#[cfg(not(windows))]
pub(super) const REASON_NO_OWNERS: &str = "models_dir のドライブは「所有権を無視」の設定になっていて、ほかのユーザーもモデルを置き換えられるため、使えません。Finder の「情報を見る」でこの設定を外すか、内蔵のディスクのフォルダを指定してください。";
/// Windows: the drive is removable or on the network (the download says
/// the same, in `onboarding-messages.ts`).
#[cfg(windows)]
pub(super) const REASON_NO_OWNERS: &str = "models_dir が外付けのドライブかネットワークの場所にあり、ほかの人もモデルを置き換えられるため、モデルを読み込みませんでした。内蔵のディスクのフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。";

/// One model file's [`ChainCheck`] (the app passes `os::fs::file_chain`).
pub(super) type Chain<'a> = dyn Fn(&Path) -> io::Result<ChainCheck> + 'a;

/// Checks each file `config` loads (the Q model only when stage 2 is on).
/// A missing file passes when the folder it would be in does: the load
/// then names it. `Err` holds the Japanese reason line.
pub(super) fn check(config: &ProofreaderConfig, chain: &Chain<'_>) -> Result<(), String> {
    let mut files = vec![config.zenz_model.as_path(), config.sudachi_dict.as_path()];
    if let Some(q_model) = &config.q_model {
        files.push(q_model);
    }
    for file in files {
        check_one(file, chain)?;
    }
    Ok(())
}

fn check_one(file: &Path, chain: &Chain<'_>) -> Result<(), String> {
    let (what, path, reason) = match chain(file) {
        Ok(ChainCheck::Kept) => return Ok(()),
        Ok(ChainCheck::Open(path)) => ("others can replace", path, REASON_REPLACEABLE),
        Ok(ChainCheck::NoOwners(path)) => (
            "ownership ignored or not a fixed disk",
            path,
            REASON_NO_OWNERS,
        ),
        Ok(ChainCheck::Synced(path)) => ("in a sync root", path, REASON_SYNCED),
        Err(error) => {
            log::line(&format!("engine: model file check failed: {error}"));
            return Err(format!(
                "モデルのファイルか、そのフォルダか、その上のフォルダを調べられなかったため、モデルを読み込みませんでした（{error}）。"
            ));
        }
    };
    // The path is logged as `models_dir` is in the `ready` line.
    log::line(&format!(
        "engine: model file refused; {what} {}",
        path.display()
    ));
    Err(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::*;

    /// What the fake answers for the refused file.
    type Answer = fn(PathBuf) -> ChainCheck;

    /// A fake `file_chain` that records what it was asked and answers
    /// `answer` for `refused`.
    fn recording<'a>(
        asked: &'a RefCell<Vec<PathBuf>>,
        refused: Option<(&'a Path, Answer)>,
    ) -> impl Fn(&Path) -> io::Result<ChainCheck> + 'a {
        move |file| {
            asked.borrow_mut().push(file.to_path_buf());
            Ok(match refused {
                Some((refused, answer)) if refused == file => answer(file.to_path_buf()),
                _ => ChainCheck::Kept,
            })
        }
    }

    const ZENZ: &str = "/m/zenz.gguf";
    const Q: &str = "/elsewhere/q.gguf";
    const DICT: &str = "/m/system.dic";

    #[test]
    fn each_loaded_file_is_asked_about() {
        let config = ProofreaderConfig::new(ZENZ, Q, DICT);
        let asked = RefCell::new(Vec::new());
        assert_eq!(check(&config, &recording(&asked, None)), Ok(()));
        let expected: Vec<PathBuf> = [ZENZ, DICT, Q].iter().map(PathBuf::from).collect();
        assert_eq!(*asked.borrow(), expected);

        // Stage 1 only: the Q model is not asked about.
        let config = ProofreaderConfig::stage1_only(ZENZ, DICT);
        let asked = RefCell::new(Vec::new());
        assert_eq!(check(&config, &recording(&asked, None)), Ok(()));
        let expected: Vec<PathBuf> = [ZENZ, DICT].iter().map(PathBuf::from).collect();
        assert_eq!(*asked.borrow(), expected);
    }

    #[test]
    fn each_refusal_has_its_reason() {
        let config = ProofreaderConfig::new(ZENZ, Q, DICT);
        let asked = RefCell::new(Vec::new());
        let refused =
            |answer: Answer| check(&config, &recording(&asked, Some((Path::new(Q), answer))));
        assert_eq!(
            refused(ChainCheck::Open),
            Err(REASON_REPLACEABLE.to_owned())
        );
        assert_eq!(refused(ChainCheck::Synced), Err(REASON_SYNCED.to_owned()));
        assert_eq!(
            refused(ChainCheck::NoOwners),
            Err(REASON_NO_OWNERS.to_owned())
        );
    }

    #[test]
    fn a_file_that_cannot_be_checked_is_refused() {
        let config = ProofreaderConfig::stage1_only(ZENZ, DICT);
        let unreadable = |_: &Path| -> io::Result<ChainCheck> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        };
        let reason = check(&config, &unreadable).expect_err("refused");
        assert!(
            reason.starts_with(
                "モデルのファイルか、そのフォルダか、その上のフォルダを調べられなかったため"
            ),
            "{reason}"
        );
    }
}
