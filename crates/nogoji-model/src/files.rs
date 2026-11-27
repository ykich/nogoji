//! 読み込む前のファイルの確認（モデルの GGUF と Sudachi の辞書）。llama.cpp・sudachi.rs に渡す前に、
//! 形の違うファイルや大きすぎるファイルを、分かるエラーで止める。

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::Serialize;
use thiserror::Error;

use crate::error::LoadError;

/// GGUF の先頭 4 バイト（マジックナンバー）
pub const GGUF_MAGIC: &[u8; 4] = b"GGUF";
/// モデルの GGUF の大きさの上限（4 GiB）。使うモデルは zenz 約 70MB、方式Q（Q8_0）約 1.5GB
pub const MAX_GGUF_BYTES: u64 = 4 << 30;
/// Sudachi の辞書（system.dic）の大きさの上限（1 GiB）。sudachidict-core は約 200MB
pub const MAX_DICTIONARY_BYTES: u64 = 1 << 30;

/// どのファイルか（エラーの表示用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    ZenzModel,
    QModel,
    SudachiDictionary,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::ZenzModel => "zenz のモデル",
            FileKind::QModel => "方式Q のモデル",
            FileKind::SudachiDictionary => "Sudachi の辞書",
        }
    }
}

/// ファイルが使えない理由。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InvalidFileReason {
    /// ディレクトリ・名前付きパイプなど、普通のファイルでない
    #[error("普通のファイルではない")]
    NotARegularFile,
    #[error("大きすぎる: {bytes} バイト（上限 {limit} バイト）")]
    TooLarge { bytes: u64, limit: u64 },
    /// 先頭が `GGUF` でない（GGUF ではない、または壊れている）
    #[error("GGUF の形式ではない（先頭が GGUF でない）")]
    NotGguf,
    #[error("読めない: {0}")]
    Unreadable(String),
}

fn missing(kind: FileKind, path: &Path) -> LoadError {
    LoadError::MissingFile {
        what: kind.as_str(),
        path: path.display().to_string(),
    }
}

fn invalid(kind: FileKind, path: &Path, reason: InvalidFileReason) -> LoadError {
    LoadError::InvalidModelFile {
        kind,
        path: path.display().to_string(),
        reason,
    }
}

/// 存在して、普通のファイルで、`limit` バイト以内か。シンボリックリンクは、たどった先で確かめる。
fn check_regular_file(kind: FileKind, path: &Path, limit: u64) -> Result<(), LoadError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(missing(kind, path)),
        Err(error) => return Err(invalid(kind, path, InvalidFileReason::Unreadable(error.to_string()))),
    };
    if !metadata.is_file() {
        return Err(invalid(kind, path, InvalidFileReason::NotARegularFile));
    }
    if metadata.len() > limit {
        let reason = InvalidFileReason::TooLarge {
            bytes: metadata.len(),
            limit,
        };
        return Err(invalid(kind, path, reason));
    }
    Ok(())
}

fn has_gguf_magic(path: &Path) -> std::io::Result<bool> {
    let mut head = [0u8; 4];
    let mut file = File::open(path)?;
    match file.read_exact(&mut head) {
        Ok(()) => Ok(&head == GGUF_MAGIC),
        // 4 バイトに満たないファイルは GGUF ではない
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn check_gguf_with_limit(kind: FileKind, path: &Path, limit: u64) -> Result<(), LoadError> {
    check_regular_file(kind, path, limit)?;
    match has_gguf_magic(path) {
        Ok(true) => Ok(()),
        Ok(false) => Err(invalid(kind, path, InvalidFileReason::NotGguf)),
        Err(error) => Err(invalid(kind, path, InvalidFileReason::Unreadable(error.to_string()))),
    }
}

/// モデルの GGUF を確かめる（存在・普通のファイル・4 GiB 以内・先頭が `GGUF`）。
pub fn check_gguf(kind: FileKind, path: &Path) -> Result<(), LoadError> {
    check_gguf_with_limit(kind, path, MAX_GGUF_BYTES)
}

/// Sudachi の辞書を確かめる（存在・普通のファイル・1 GiB 以内）。中身の形は sudachi.rs が確かめる。
pub fn check_dictionary(path: &Path) -> Result<(), LoadError> {
    check_regular_file(FileKind::SudachiDictionary, path, MAX_DICTIONARY_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 試験ごとに別の名前の小さなファイルを作り、終わったら消す
    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let path = std::env::temp_dir().join(format!("nogoji-model-files-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("一時ファイルを書ける");
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn reason(result: Result<(), LoadError>) -> Option<InvalidFileReason> {
        match result {
            Err(LoadError::InvalidModelFile { reason, .. }) => Some(reason),
            _ => None,
        }
    }

    #[test]
    fn a_small_file_starting_with_gguf_passes() {
        let file = TempFile::new("ok.gguf", b"GGUF\x03\x00\x00\x00rest");
        assert!(check_gguf(FileKind::ZenzModel, &file.0).is_ok());
    }

    #[test]
    fn a_file_without_the_gguf_magic_is_rejected() {
        let file = TempFile::new("bad.gguf", b"PK\x03\x04 not a gguf");
        assert_eq!(
            reason(check_gguf(FileKind::QModel, &file.0)),
            Some(InvalidFileReason::NotGguf)
        );
        let short = TempFile::new("short.gguf", b"GG");
        assert_eq!(
            reason(check_gguf(FileKind::QModel, &short.0)),
            Some(InvalidFileReason::NotGguf)
        );
        let empty = TempFile::new("empty.gguf", b"");
        assert_eq!(
            reason(check_gguf(FileKind::QModel, &empty.0)),
            Some(InvalidFileReason::NotGguf)
        );
    }

    #[test]
    fn a_file_over_the_limit_is_rejected_before_reading() {
        let file = TempFile::new("big.gguf", b"GGUF0123456789");
        assert_eq!(
            reason(check_gguf_with_limit(FileKind::ZenzModel, &file.0, 8)),
            Some(InvalidFileReason::TooLarge { bytes: 14, limit: 8 })
        );
    }

    #[test]
    fn a_directory_is_not_a_regular_file() {
        let dir = std::env::temp_dir();
        assert_eq!(
            reason(check_gguf(FileKind::ZenzModel, &dir)),
            Some(InvalidFileReason::NotARegularFile)
        );
        assert_eq!(reason(check_dictionary(&dir)), Some(InvalidFileReason::NotARegularFile));
    }

    #[test]
    fn a_missing_file_is_still_missing_file() {
        let path = Path::new("/nonexistent/nogoji/model.gguf");
        assert!(matches!(
            check_gguf(FileKind::QModel, path),
            Err(LoadError::MissingFile {
                what: "方式Q のモデル",
                ..
            })
        ));
    }

    #[test]
    fn a_dictionary_only_needs_to_be_a_regular_file_within_the_limit() {
        let file = TempFile::new("system.dic", b"not checked for magic");
        assert!(check_dictionary(&file.0).is_ok());
        assert_eq!(
            reason(check_regular_file(FileKind::SudachiDictionary, &file.0, 4)),
            Some(InvalidFileReason::TooLarge { bytes: 21, limit: 4 })
        );
    }

    #[test]
    fn limits_are_four_and_one_gibibytes() {
        assert_eq!(MAX_GGUF_BYTES, 4 * 1024 * 1024 * 1024);
        assert_eq!(MAX_DICTIONARY_BYTES, 1024 * 1024 * 1024);
    }
}
