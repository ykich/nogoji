//! nogoji のモデルを動かす部分。Python の試作（`eval/nogoji_eval`）の本番の設定と同じ判定をする。
//!
//! - 段階1（方式C）… [`stage1`]: SudachiPy 相当の形態素解析（分割単位 C）と zenz-v3.2-small で、
//!   同じ読みの漢字語の取り違えを直す（設定 `both-m3-noproper`）。最初に、1字ずつに割れた漢字の並びを直す
//!   （[`split_kanji`]。Rust だけ。段階2 のモデルの採点を使う）
//! - 段階2（方式Q）… [`stage2`]: 微調整した Sarashina2.2-1B に行ごとに通す（貪欲法、繰り返しの罰則なし）
//! - 絞り込み … `nogoji_core::final_output`（1か所の変更は 2 文字まで）
//! - ひらがなにする処理 … [`kana_style`]: 最後に、ひらがなで書くのがふつうの語をひらがなにする（Rust だけ）
//!
//! アプリからは [`Proofreader`]（`llama` フィーチャー）を使う。モデルと辞書を1回だけ読み込み、何度でも呼べる。
//! 段取り（[`pipeline::proofread_with`]）はモデルを trait で受け取るので、偽物のモデルで試験できる。
//!
//! 位置の単位は、すべて文字（Unicode スカラー値）の番号（`nogoji_core` と同じ）。

pub mod error;
pub mod files;
pub mod intent_fix;
pub mod kana_style;
pub(crate) mod kanji_addition;
pub(crate) mod kanji_deletion;
pub mod logprob;
pub(crate) mod orphan_half;
pub mod pipeline;
mod pipeline_romaji;
pub mod q_format;
pub mod romaji;
pub mod romaji_full;
pub mod score_gate;
mod shared_analyzer;
pub mod span_map;
pub mod split_kanji;
pub mod stage1;
pub(crate) mod stage1_merge;
pub(crate) mod stage1_mixed_kana;
pub mod stage2;
#[cfg(feature = "sudachi")]
mod sudachi_analyzer;
pub mod zenz_text;

#[cfg(feature = "llama")]
mod llama;
#[cfg(feature = "llama")]
mod proofreader;

pub use error::{LoadError, ModelError, ProofreadError};
pub use pipeline::{Pipeline, ProofreadResult, Timings};
pub use stage1::{Analyzer, Candidate, KanaKanjiModel, SettingsError, Stage1Edit, Stage1Output, Stage1Settings};
pub use stage2::{FinishReason, Generation, SkipReason, SkippedLine, Stage2Output, TextGenerator};

#[cfg(feature = "llama")]
pub use llama::sarashina::{JudgeDisabled, JudgeStatus};
#[cfg(feature = "llama")]
pub use llama::{gpu_found, FlashAttention, QModelOptions, ZenzOptions};
#[cfg(feature = "llama")]
pub use proofreader::{LoadTimings, Proofreader, ProofreaderConfig};
