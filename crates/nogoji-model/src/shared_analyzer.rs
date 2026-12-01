//! 共有した解析器（`Arc<A>`）を、そのまま段階1 の形態素解析として使う（`Proofreader` は辞書を `Arc<SudachiReading>` で持つ）。

use std::sync::Arc;

use nogoji_core::{DetailedMorpheme, Morpheme, ReadingError};

use crate::stage1::Analyzer;

/// 共有した解析器（`Arc`）も、そのまま解析器として使う（`Proofreader` は辞書を `Arc<SudachiReading>` で持つ）。
impl<A: Analyzer + ?Sized> Analyzer for Arc<A> {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        (**self).tokenize(text)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        (**self).reading(text)
    }

    fn dictionary_readings(&self, surface: &str) -> Result<Vec<String>, ReadingError> {
        (**self).dictionary_readings(surface)
    }

    fn dictionary_entries(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
        (**self).dictionary_entries(surface)
    }

    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        (**self).tokenize_with_oov(text)
    }

    fn tokenize_detailed(&self, text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
        (**self).tokenize_detailed(text)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// 呼ばれた関数の名前を残し、関数ごとに違う答えを返す解析器。
    #[derive(Default)]
    struct Recording {
        calls: Mutex<Vec<&'static str>>,
    }

    fn morpheme(surface: &str) -> Morpheme {
        Morpheme {
            surface: surface.to_string(),
            reading: String::new(),
            start: 0,
            end: surface.chars().count(),
            pos: Vec::new(),
        }
    }

    impl Recording {
        fn record(&self, name: &'static str) {
            self.calls.lock().expect("記録").push(name);
        }
    }

    impl Analyzer for Recording {
        fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
            self.record("tokenize");
            Ok(vec![morpheme(text)])
        }

        fn reading(&self, text: &str) -> Result<String, ReadingError> {
            self.record("reading");
            Ok(format!("読み:{text}"))
        }

        fn dictionary_readings(&self, surface: &str) -> Result<Vec<String>, ReadingError> {
            self.record("dictionary_readings");
            Ok(vec![format!("辞書の読み:{surface}")])
        }

        fn dictionary_entries(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
            self.record("dictionary_entries");
            Ok(vec![(surface.to_string(), "見出し".to_string())])
        }

        fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
            self.record("tokenize_with_oov");
            Ok(vec![(morpheme(text), true)])
        }

        fn tokenize_detailed(&self, text: &str) -> Result<Option<Vec<DetailedMorpheme>>, ReadingError> {
            self.record("tokenize_detailed");
            Ok(Some(vec![DetailedMorpheme {
                morpheme: morpheme(text),
                oov: false,
                dictionary_form: "辞書形".to_string(),
            }]))
        }
    }

    #[test]
    fn every_method_of_a_shared_analyzer_goes_to_the_inner_one() {
        // 既定の実装のある関数（dictionary_readings / dictionary_entries / tokenize_detailed）も、既定でなく中の実装に渡る
        let shared = Arc::new(Recording::default());
        assert_eq!(shared.tokenize("甲").expect("解析"), vec![morpheme("甲")]);
        assert_eq!(shared.reading("甲").expect("読み"), "読み:甲");
        assert_eq!(shared.dictionary_readings("甲").expect("辞書"), vec!["辞書の読み:甲"]);
        assert_eq!(
            shared.dictionary_entries("甲").expect("辞書"),
            vec![("甲".to_string(), "見出し".to_string())]
        );
        assert_eq!(
            shared.tokenize_with_oov("甲").expect("解析"),
            vec![(morpheme("甲"), true)]
        );
        assert_eq!(
            shared.tokenize_detailed("甲").expect("解析"),
            Some(vec![DetailedMorpheme {
                morpheme: morpheme("甲"),
                oov: false,
                dictionary_form: "辞書形".to_string()
            }])
        );
        assert_eq!(
            *shared.calls.lock().expect("記録"),
            [
                "tokenize",
                "reading",
                "dictionary_readings",
                "dictionary_entries",
                "tokenize_with_oov",
                "tokenize_detailed"
            ]
        );
    }
}
