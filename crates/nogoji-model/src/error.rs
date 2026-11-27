//! エラーの型。

use nogoji_core::{EditError, FilterError, ReadingError};
use thiserror::Error;

use crate::files::{FileKind, InvalidFileReason};

/// モデルを動かすところで起きたエラー。
#[derive(Debug, Error)]
pub enum ModelError {
    /// 入力がモデルのコンテキストに入らない。段階1 はその語（文）だけを諦めて先へ進む
    #[error("トークン数が上限 {limit} を超える: {tokens}")]
    ContextOverflow { tokens: usize, limit: usize },
    #[error("プロンプトが空")]
    EmptyPrompt,
    /// llama.cpp の呼び出しに失敗した
    #[error("llama.cpp の {operation} に失敗: {message}")]
    Llama { operation: &'static str, message: String },
}

impl ModelError {
    #[cfg(feature = "llama")]
    pub(crate) fn llama(operation: &'static str, error: impl std::fmt::Display) -> Self {
        ModelError::Llama {
            operation,
            message: error.to_string(),
        }
    }
}

/// 読み込み（`Proofreader::load`）の失敗。
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("ファイルが見つからない（{what}）: {path}")]
    MissingFile { what: &'static str, path: String },
    /// ファイルはあるが、使えない形（普通のファイルでない・大きすぎる・GGUF でない）
    #[error("ファイルが使えない（{}）: {path}: {reason}", kind.as_str())]
    InvalidModelFile {
        kind: FileKind,
        path: String,
        reason: InvalidFileReason,
    },
    #[error("Sudachi の辞書を開けない: {0}")]
    Dictionary(#[from] ReadingError),
    #[error("モデルを読み込めない（{what}）: {source}")]
    Model {
        what: &'static str,
        #[source]
        source: ModelError,
    },
    #[error("設定が不正: {0}")]
    InvalidConfig(String),
    /// 読み込み直後の1回目（温め）に失敗した
    #[error("温めに失敗: {0}")]
    WarmUp(#[source] Box<ProofreadError>),
}

/// 校閲1回（`proofread`）の失敗。
#[derive(Debug, Error)]
pub enum ProofreadError {
    /// 呼び出し側が取り消した
    #[error("取り消された")]
    Cancelled,
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Reading(#[from] ReadingError),
    #[error(transparent)]
    Edit(#[from] EditError),
    #[error(transparent)]
    Filter(#[from] FilterError),
    /// 段階2（方式Q）を読み込んでいない（段階1 だけで読み込んだ `Proofreader`）
    #[error("段階2 のモデルを読み込んでいない（段階1 だけの設定）")]
    Stage2Disabled,
}
