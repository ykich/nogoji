//! Sudachi（`nogoji_core::SudachiReading`、分割単位 C）を段階1 の形態素解析として使う（`sudachi` フィーチャー）。

use nogoji_core::{DetailedMorpheme, Morpheme, Reading, ReadingError, SudachiReading};

use crate::stage1::Analyzer;

impl Analyzer for SudachiReading {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        SudachiReading::tokenize(self, text)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        Reading::reading(self, text)
    }

    /// 辞書で表記がちょうど `surface` の語の読み（SudachiPy の `Dictionary.lookup` で、表記が同じものだけ）。
    fn dictionary_readings(&self, surface: &str) -> Result<Vec<String>, ReadingError> {
        Ok(self
            .lookup(surface)?
            .into_iter()
            .filter(|(found, _)| found == surface)
            .map(|(_, reading)| reading)
            .collect())
    }

    fn dictionary_entries(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
        self.lookup(surface)
    }

    /// 辞書にない語は Sudachi の `is_oov()`（読みは表記と同じになるので、読みからは決めない）。
    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        SudachiReading::tokenize_with_oov(self, text)
    }

    fn tokenize_detailed(&self, text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
        SudachiReading::tokenize_detailed(self, text).map(Some)
    }
}
