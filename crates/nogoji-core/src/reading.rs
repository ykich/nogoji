//! 文の読み（片仮名）を求める口。strict の絞り込み（読みが変わらない変更を戻す）で使う。

use std::error::Error;
use std::fmt;
use std::sync::Arc;

/// 元のエラー（sudachi.rs のエラーなど）。`ReadingError` を `Clone` にするため `Arc` で持つ
type Cause = Arc<dyn Error + Send + Sync + 'static>;

/// 読みを求められなかった。絞り込みは、その変更を「元に戻す」側に倒す。
///
/// 元のエラーがあれば `source()` で取り出せる。等しいかどうかは、説明の文だけで比べる。
#[derive(Debug, Clone)]
pub struct ReadingError {
    message: String,
    source: Option<Cause>,
}

impl ReadingError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    /// 元のエラー `source` を持たせて作る。
    pub fn with_source(message: impl Into<String>, source: impl Error + Send + Sync + 'static) -> Self {
        Self {
            message: message.into(),
            source: Some(Arc::new(source)),
        }
    }
}

impl fmt::Display for ReadingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "読みを求められなかった: {}", self.message)?;
        if let Some(source) = &self.source {
            write!(formatter, ": {source}")?;
        }
        Ok(())
    }
}

impl Error for ReadingError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source.as_deref().map(|cause| cause as &(dyn Error + 'static))
    }
}

impl PartialEq for ReadingError {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

impl Eq for ReadingError {}

/// 文全体の読みを返す。読みのない語（記号・英数字など）は表記のままつなぐ。
///
/// アプリでは辞書を1回だけ開いて、`Arc<dyn Reading>` でスレッドをまたいで共有する想定なので、`Send + Sync` を求める。
pub trait Reading: Send + Sync {
    fn reading(&self, text: &str) -> Result<String, ReadingError>;
}

impl<F: Fn(&str) -> Result<String, ReadingError> + Send + Sync> Reading for F {
    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        self(text)
    }
}

/// 形態素1つ。Python の `zenz_reading.Morpheme` と同じ中身。
///
/// 位置（`start` / `end`）は文字（Unicode スカラー値）の番号。読みは片仮名で、辞書にない語は空文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Morpheme {
    pub surface: String,
    pub reading: String,
    pub start: usize,
    pub end: usize,
    /// 品詞（例: `["名詞", "固有名詞", "人名", "名", "*", "*"]`）
    pub pos: Vec<String>,
}

/// 形態素1つに、辞書にない語（Sudachi の未知語。`is_oov()`）か・辞書形（`dictionary_form()`）を添えたもの。
/// nogoji-model の意図どおりの直し（`intent_fix`）が使う（Python の試作は SudachiPy の同じ値を見る）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedMorpheme {
    pub morpheme: Morpheme,
    pub oov: bool,
    /// 辞書形（例: 「し」→「する」）。未知語は表記と同じ
    pub dictionary_form: String,
}

/// 品詞のこの要素があれば固有名詞（Python の `PROPER_NOUN_POS`）
const PROPER_NOUN_POS: &str = "固有名詞";

impl Morpheme {
    pub fn is_proper_noun(&self) -> bool {
        self.pos.iter().any(|part| part == PROPER_NOUN_POS)
    }
}

#[cfg(feature = "sudachi")]
pub use with_sudachi::SudachiReading;

#[cfg(feature = "sudachi")]
mod with_sudachi {
    use std::path::Path;

    use sudachi::analysis::mlist::MorphemeList;
    use sudachi::analysis::stateless_tokenizer::StatelessTokenizer;
    use sudachi::analysis::Tokenize;
    use sudachi::config::Config;
    use sudachi::dic::dictionary::JapaneseDictionary;
    use sudachi::dic::subset::InfoSubset;
    use sudachi::prelude::Mode;

    use super::{DetailedMorpheme, Morpheme, Reading, ReadingError};

    /// sudachi.rs で読みを求める。Python の `zenz_reading.Analyzer.reading` と同じ（分割単位 C）。
    ///
    /// 辞書（`system.dic`）は同梱しない。検証と同じ結果にするには、SudachiPy と同じ版の辞書を渡す。
    /// 設定と文字の定義（char.def など）は、sudachi.rs に埋め込まれているものを使う。
    pub struct SudachiReading {
        dictionary: JapaneseDictionary,
    }

    impl SudachiReading {
        /// `system_dic` は SudachiDict の `system.dic` のパス。
        pub fn open(system_dic: &Path) -> Result<Self, ReadingError> {
            let config = Config::new(None, None, Some(system_dic.to_path_buf()))
                .map_err(|error| ReadingError::with_source("設定を作れない", error))?;
            let dictionary = JapaneseDictionary::from_cfg(&config).map_err(|error| {
                ReadingError::with_source(format!("辞書を開けない（{}）", system_dic.display()), error)
            })?;
            Ok(Self { dictionary })
        }

        /// 辞書を、解析せずに引く（SudachiPy の `Dictionary.lookup` と同じ）。返すのは (表記, 読み) の並び（辞書の順）。
        ///
        /// 引く前に、辞書の入力の正規化（全角・半角など）をかける。表記は正規化した後のもの。
        /// 索引に載っていない語は返らない。
        pub fn lookup(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
            if surface.is_empty() {
                return Ok(Vec::new());
            }
            let mut list = MorphemeList::empty(&self.dictionary);
            list.lookup(surface, InfoSubset::all())
                .map_err(|error| ReadingError::with_source("辞書を引けない", error))?;
            Ok(list
                .iter()
                .map(|m| (m.surface().to_string(), m.reading_form().to_string()))
                .collect())
        }

        /// 形態素に分ける（分割単位 C）。Python の `zenz_reading.Analyzer.tokenize` と同じ。空文字なら空の列。
        ///
        /// 長すぎる入力（約49KB 超）はエラーになる。黙って切り詰めない。
        pub fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
            Ok(self
                .tokenize_with_oov(text)?
                .into_iter()
                .map(|(morpheme, _)| morpheme)
                .collect())
        }

        /// `tokenize` と同じ形態素に、辞書にない語（未知語として切り出した語。SudachiPy の `is_oov()`）かを添えたもの。
        pub fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
            Ok(self
                .tokenize_detailed(text)?
                .into_iter()
                .map(|detailed| (detailed.morpheme, detailed.oov))
                .collect())
        }

        /// `tokenize_with_oov` に、辞書形（SudachiPy の `dictionary_form()`）も添えたもの。
        pub fn tokenize_detailed(&self, text: &str) -> Result<Vec<DetailedMorpheme>, ReadingError> {
            if text.is_empty() {
                return Ok(Vec::new());
            }
            let tokenizer = StatelessTokenizer::new(&self.dictionary);
            let morphemes = tokenizer
                .tokenize(text, Mode::C, false)
                .map_err(|error| ReadingError::with_source("形態素解析に失敗", error))?;
            Ok(morphemes
                .iter()
                .map(|morpheme| DetailedMorpheme {
                    morpheme: Morpheme {
                        surface: morpheme.surface().to_string(),
                        reading: morpheme.reading_form().to_string(),
                        // begin() / end() はバイト単位。文字単位は begin_c() / end_c()
                        start: morpheme.begin_c(),
                        end: morpheme.end_c(),
                        pos: morpheme.part_of_speech().to_vec(),
                    },
                    oov: morpheme.is_oov(),
                    dictionary_form: morpheme.dictionary_form().to_string(),
                })
                .collect())
        }

        /// 辞書のすべての語を (見出しの表記, 読み) で `visit` に渡す（SudachiPy の `Dictionary.entries()` と同じ語。
        /// 索引に載っていない語（ほかの語の分割にだけ使う語）も含む。順は決まっていない）。
        pub fn for_each_entry(&self, mut visit: impl FnMut(&str, &str)) -> Result<(), ReadingError> {
            for entry in self
                .dictionary
                .entries_subset(InfoSubset::HEADWORD | InfoSubset::READING_FORM)
            {
                let entry = entry.map_err(|error| ReadingError::with_source("辞書の語を読めない", error))?;
                visit(entry.surface(), entry.reading_form());
            }
            Ok(())
        }
    }

    impl Reading for SudachiReading {
        fn reading(&self, text: &str) -> Result<String, ReadingError> {
            if text.is_empty() {
                return Ok(String::new());
            }
            let tokenizer = StatelessTokenizer::new(&self.dictionary);
            // 長すぎる入力（約49KB 超）はエラーになる。黙って切り詰めない
            let morphemes = tokenizer
                .tokenize(text, Mode::C, false)
                .map_err(|error| ReadingError::with_source("形態素解析に失敗", error))?;
            let mut reading = String::new();
            for morpheme in morphemes.iter() {
                let form = morpheme.reading_form();
                if form.is_empty() {
                    reading.push_str(&morpheme.surface());
                } else {
                    reading.push_str(form);
                }
            }
            Ok(reading)
        }
    }
}
