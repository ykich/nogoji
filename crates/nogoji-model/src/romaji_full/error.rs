//! 全文ローマ字の段階のエラー。流れ（`pipeline`）は、取り消しのほかは段階を飛ばして先へ進む。

use nogoji_core::{EditError, ReadingError};
use thiserror::Error;

use crate::error::ModelError;

#[derive(Debug, Error)]
pub enum RomajiFullError {
    /// 呼び出し側が取り消した
    #[error("取り消された")]
    Cancelled,
    #[error(transparent)]
    Model(#[from] ModelError),
    /// 表にない英単語の判定か、文の読み（Sudachi）に失敗した
    #[error(transparent)]
    Reading(#[from] ReadingError),
    /// 元の文での位置が負になった（置き換えの記録の食い違い）
    #[error("元の文での位置が負になる: {position} − {shift}")]
    NegativePosition { position: usize, shift: isize },
    /// 消す空白・句読点を含めた置き換えの範囲が、文の外に出た（規則の食い違い）
    #[error("置き換えの範囲が文の外: [{start}, {end})（文字数 {length}）")]
    OutOfRange { start: usize, end: usize, length: usize },
    /// 候補があるのに、いちばん良い候補が決まらない（点数が NaN など）
    #[error("候補があるのに、いちばん良い候補が決まらない")]
    NoBestOption,
    /// 記録から作り直した置き換えが重なるか、文の外に出た（`materialize`）
    #[error(transparent)]
    Edit(#[from] EditError),
}
