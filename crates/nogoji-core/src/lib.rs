//! nogoji のモデルに依存しない部品。Python の試作（`eval/nogoji_eval`）と同じ結果を出す。
//!
//! - [`protected_spans`] … 触ってはいけない範囲（コードブロック・インラインコード・URL）
//! - [`split_pieces`] … モデルに渡す単位（全文・行・文）に入力を分ける
//! - [`changes`] / [`apply_edits`] … 変更の取り出しと当てはめ
//! - [`final_output`]（[`normalize_output`] → [`is_wrapped_output`] → [`filter_edits`]）… 段階2 の出力の絞り込み
//! - [`side_by_side`] … 修正前と修正後を左右に並べる表示用のモデル
//! - [`kana_style_edits`] / [`apply_kana_style`] … ひらがなで書くのがふつうの語を、ひらがなにする（Rust だけ）
//!
//! # 位置の単位
//! 公開している位置（`Span` / `Edit` / `CharRange` など）は、すべて「文字（Unicode スカラー値）の番号」。
//! Python の `str` の添字と同じで、UTF-8 のバイト位置でも、JavaScript の文字列の添字（UTF-16）でもない。

pub mod difflib;
mod edits;
mod filter;
mod kana_style;
mod protected;
pub mod pytext;
mod reading;
mod side_by_side;
mod split;
mod text;
mod unicode_tables;

pub use edits::{changes, WRAPPED_MIN_EXTRA_CHARS};
pub use filter::{
    filter_edits, final_output, is_wrapped_output, normalize_output, FilterError, FilterOptions, FilterResult,
    KeptEdit, RevertReason, RevertedChange, RevertedEdit, Stage2Outcome, Stage2Status, Strictness,
    DEFAULT_MAX_EDIT_CHARS,
};
pub use kana_style::{apply_kana_style, kana_style_edits, KanaEdit};
pub use protected::protected_spans;
#[cfg(feature = "sudachi")]
pub use reading::SudachiReading;
pub use reading::{DetailedMorpheme, Morpheme, Reading, ReadingError};
pub use side_by_side::{side_by_side, CharRange, DiffRow, SideBySideDiff, COLLAPSE_MIN_TOTAL_LINES, CONTEXT_LINES};
pub use split::{split_pieces, split_sentence_spans, InvalidSplitMode, Piece, SplitMode};
pub use text::{apply_edits, has_kanji, is_kanji, overlaps_any, Edit, EditError, Span};
