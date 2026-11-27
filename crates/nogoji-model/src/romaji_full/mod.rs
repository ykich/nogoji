//! 全文ローマ字の段階: IME をオフのまま打ったローマ字の並びを、日本語に直す。
//! Python の試作 `eval/nogoji_eval/romaji_full.py`（`RomajiFullFixer.fix`）と同じ結果を出す。

pub mod chars;
pub mod command;
mod error;
mod fixer;
pub mod guess;
pub mod judge;
pub mod judge_apply;
pub mod kana;
mod kept;
mod lattice;
pub mod materialize;
pub mod multi_caps;
pub mod name_split;
mod names;
pub mod phrase;
mod rank;
pub mod record;
pub mod rules;
pub mod runs;
pub mod sections;
pub mod segment;
pub mod spacing;
mod splits;
mod stage;
pub mod symbol_index;
pub mod table;
mod tails;
pub mod user_tables;
pub mod user_words;

pub use error::RomajiFullError;
pub use fixer::{FullFixer, Reader, DEFAULT_THRESHOLD};
pub use judge::{judge_output, JudgedOutput, LineScore, LineScorer, VerdictCounts};
pub use record::{OptionRecord, RomajiFullOutput, RunRecord};
pub use stage::{reading_keeping_latin, run_romaji_full, run_romaji_full_with, sudachi_english_word};
pub use user_tables::UserWordTables;
pub use user_words::{UserWords, UserWordsError};
