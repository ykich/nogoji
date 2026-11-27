//! 段階の入口: 形態素解析（Sudachi）から、表にない英単語の判定と文の読みを作って、全文ローマ字の段階を通す。
//!
//! Python の `SudachiWords`（辞書にある英字の語か）と `SudachiReader`（英字を含む語は表記のまま読む）と同じ。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use nogoji_core::pytext::is_space;
use nogoji_core::{Morpheme, ReadingError};

use super::error::RomajiFullError;
use super::fixer::FullFixer;
use super::record::RomajiFullOutput;
use super::table::bundled_table;
use super::user_tables::UserWordTables;
use crate::stage1::{Analyzer, KanaKanjiModel};
use crate::zenz_text::{is_katakana_reading, is_latin};

/// Sudachi 辞書にある英字の語か（打ち方の小文字で引き、読みが片仮名のもの）。`entries` は辞書を引いた (表記, 読み)。
pub fn sudachi_english_word(entries: &[(String, String)], word: &str) -> bool {
    entries
        .iter()
        .any(|(surface, reading)| surface.to_lowercase() == word && is_katakana_reading(reading))
}

/// 文の読み（片仮名）。英字を含む語は表記のまま（Excel をエクセルと読ませない）。読みのない語も表記のまま。
///
/// 空白だけの語も表記のまま（Sudachi は英単語の間の空白を「キゴウ」と読む。残した空白のある候補 npm run build… が、
/// 読みの違いの罰を受けないように。2026-11-25）。
pub fn reading_keeping_latin(morphemes: &[Morpheme]) -> String {
    morphemes
        .iter()
        .map(|m| {
            let blank = !m.surface.is_empty() && m.surface.chars().all(is_space);
            if m.surface.chars().any(is_latin) || blank || m.reading.is_empty() {
                m.surface.as_str()
            } else {
                m.reading.as_str()
            }
        })
        .collect()
}

/// 表にない英単語かの答えを覚えておく語の数（Python の `EXTRA_WORD_CACHE_SIZE`）
const EXTRA_WORD_CACHE_SIZE: usize = 4096;

/// 全文ローマ字の段階を、同梱の英単語の表と、`analyzer` の辞書・読みで通す（Python の既定の `RomajiFullFixer` と同じ）。
pub fn run_romaji_full<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    threshold: f64,
    cancel: &AtomicBool,
) -> Result<RomajiFullOutput, RomajiFullError> {
    run_romaji_full_with(model, analyzer, text, threshold, cancel, None)
}

/// `run_romaji_full` に、利用者の語（同梱の表から作った `UserWordTables::new(words, bundled_table())`）を足したもの
/// （Python の `RomajiFullFixer(user_words=…)`）。`None` なら `run_romaji_full` と同じ。
pub fn run_romaji_full_with<M: KanaKanjiModel, A: Analyzer>(
    model: &mut M,
    analyzer: &A,
    text: &str,
    threshold: f64,
    cancel: &AtomicBool,
    user: Option<&UserWordTables>,
) -> Result<RomajiFullOutput, RomajiFullError> {
    // 並びを見つけ直すたびに同じ語を引くので、答えを覚えておく（Python の lru_cache と同じく、結果は変わらない）
    let cache: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    let extra = |word: &str| -> Result<bool, ReadingError> {
        if let Some(&known) = cache.borrow().get(word) {
            return Ok(known);
        }
        let known = sudachi_english_word(&analyzer.dictionary_entries(word)?, word);
        let mut cache = cache.borrow_mut();
        if cache.len() >= EXTRA_WORD_CACHE_SIZE {
            cache.clear(); // 長く動かしても増え続けないように
        }
        cache.insert(word.to_string(), known);
        Ok(known)
    };
    let reader =
        |output: &str| -> Result<String, ReadingError> { Ok(reading_keeping_latin(&analyzer.tokenize(output)?)) };
    let mut fixer = FullFixer::new(model, bundled_table(), Some(&extra), Some(&reader), cancel);
    if let Some(user) = user {
        fixer = fixer.with_user_words(user);
    }
    fixer.fix(text, threshold)
}
