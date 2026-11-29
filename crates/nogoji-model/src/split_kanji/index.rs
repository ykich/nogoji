//! 1字ずつに割れた漢字を直す処理の読みの索引（Python の試作 `sk-probe/build_index.py` の `char_readings` と
//! `word_readings` と同じ中身）。Sudachi の辞書のすべての語（`SudachiReading::for_each_entry`。索引に載っていない語も
//! 含む）から、読み込みのときに1回だけ作る。
//!
//! - 漢字1字の語: 字ごとに、読み（平仮名）と、その読みの語の数
//! - 漢字2字以上の語: 読み（平仮名）の集まり。「ある語の読みか」「ある語の読みの頭（読みより短い）か」を引く
//!
//! どちらも、表記が漢字だけで、読みを平仮名にしたものが平仮名と「ー」だけの語に限る（品詞は問わない。固有名詞も入る）。
//! 読みの集まりは、平仮名1字を1バイトにして1つの並びにつなぎ、位置（u32）を並べて二分探索で引く
//! （約 64 万個。読み 約 7.3MB と位置 約 2.6MB）。作る途中も、語ごとに別の領域を取らない。

use std::collections::HashMap;

use nogoji_core::is_kanji;
use serde::Serialize;

/// 平仮名の範囲（ぁ〜ゖ）。1バイトにするときは、この範囲の字を `HIRAGANA_BASE` からの差にする
const HIRAGANA_FIRST: char = 'ぁ';
const HIRAGANA_LAST: char = 'ゖ';
const HIRAGANA_BASE: u32 = 0x3040;
/// 長音記号。読みに入ってよい字（バイトは平仮名の後なので、バイトの順は字の番号の順と同じ）
const LONG_VOWEL_MARK: char = 'ー';
const LONG_VOWEL_BYTE: u8 = 0x60;
/// 片仮名を平仮名にする範囲（ァ〜ヶ）と差（Python の `hira`）
const KATAKANA_FIRST: char = 'ァ';
const KATAKANA_LAST: char = 'ヶ';
const KANA_OFFSET: u32 = 0x60;

/// 片仮名（ァ〜ヶ）を平仮名にする。ほかの字はそのまま（Python の試作の `hira`）。
pub fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if (KATAKANA_FIRST..=KATAKANA_LAST).contains(&ch) {
                char::from_u32(u32::from(ch) - KANA_OFFSET).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// 読みの1字を1バイトにする（平仮名と「ー」だけ。ほかの字は `None`）。
fn encode_char(ch: char) -> Option<u8> {
    if (HIRAGANA_FIRST..=HIRAGANA_LAST).contains(&ch) {
        u8::try_from(u32::from(ch) - HIRAGANA_BASE).ok()
    } else if ch == LONG_VOWEL_MARK {
        Some(LONG_VOWEL_BYTE)
    } else {
        None
    }
}

/// 読みを1バイトずつの並びにする。空か、平仮名と「ー」のほかの字があれば `None`（Python の `is_hira` が偽）。
pub(crate) fn encode(reading: &str) -> Option<Vec<u8>> {
    if reading.is_empty() {
        return None;
    }
    reading.chars().map(encode_char).collect()
}

/// `encode` の逆（1バイトを1字に戻す）。
pub(crate) fn decode(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter_map(|&byte| {
            if byte == LONG_VOWEL_BYTE {
                Some(LONG_VOWEL_MARK)
            } else {
                char::from_u32(HIRAGANA_BASE + u32::from(byte))
            }
        })
        .collect()
}

/// 索引を作れなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IndexError {
    /// 読みの合計が u32 の位置で表せない（4 GiB 超。SudachiDict では約 10MB なので起きない）
    #[error("読みの索引が大きすぎる")]
    TooLarge,
}

/// 漢字1字の語の、字ごとの読み（平仮名）と語の数。読みは辞書で最初に出てきた順。
#[derive(Debug, Default)]
struct CharReadings {
    by_char: HashMap<char, Vec<(String, usize)>>,
}

impl CharReadings {
    fn add(&mut self, ch: char, reading: &str) {
        let readings = self.by_char.entry(ch).or_default();
        match readings.iter_mut().find(|(known, _)| known == reading) {
            Some((_, count)) => *count += 1,
            None => readings.push((reading.to_string(), 1)),
        }
    }
}

/// 読みを1つの並び `bytes` につないだもの。`starts[i]` が i 番目の読みの始まり、`starts` の最後は終わりの位置。
#[derive(Debug, Default)]
struct PackedReadings {
    bytes: Vec<u8>,
    starts: Vec<u32>,
}

impl PackedReadings {
    fn len(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    fn key(&self, index: usize) -> &[u8] {
        &self.bytes[self.starts[index] as usize..self.starts[index + 1] as usize]
    }

    /// 読みを1つ足す。並びが u32 の位置で表せなくなるなら `TooLarge`。
    fn push(&mut self, key: &[u8]) -> Result<(), IndexError> {
        if self.starts.is_empty() {
            self.starts.push(0);
        }
        self.bytes.extend_from_slice(key);
        let end = u32::try_from(self.bytes.len()).map_err(|_| IndexError::TooLarge)?;
        self.starts.push(end);
        Ok(())
    }

    /// 読みを並べ替えて重なりを除いた、新しい並び（古い並びは捨てる）。
    fn sorted(self) -> Result<Self, IndexError> {
        let count = u32::try_from(self.len()).map_err(|_| IndexError::TooLarge)?;
        let mut order: Vec<u32> = (0..count).collect();
        order.sort_unstable_by(|&a, &b| self.key(a as usize).cmp(self.key(b as usize)));
        order.dedup_by(|a, b| self.key(*a as usize) == self.key(*b as usize));
        let mut sorted = Self {
            bytes: Vec::with_capacity(order.iter().map(|&i| self.key(i as usize).len()).sum()),
            starts: Vec::with_capacity(order.len() + 1),
        };
        for &index in &order {
            sorted.push(self.key(index as usize))?;
        }
        Ok(sorted)
    }

    /// `query` 以上の最初の読みの番号。
    fn lower_bound(&self, query: &[u8]) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = (low + high) / 2;
            if self.key(middle) < query {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }

    fn contains(&self, query: &[u8]) -> bool {
        let index = self.lower_bound(query);
        index < self.len() && self.key(index) == query
    }

    /// `query` より長く、`query` で始まる読みがあるか（`query` が読みの頭か）。
    fn has_longer_with_prefix(&self, query: &[u8]) -> bool {
        let mut index = self.lower_bound(query);
        if index < self.len() && self.key(index) == query {
            index += 1;
        }
        index < self.len() && self.key(index).starts_with(query)
    }
}

/// 読みの索引を、辞書の語を1つずつ足して作る。
#[derive(Debug, Default)]
pub struct KanjiReadingIndexBuilder {
    chars: CharReadings,
    words: PackedReadings,
    error: Option<IndexError>,
}

impl KanjiReadingIndexBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// 辞書の語1つ（表記と、辞書の読み（片仮名））を足す。表記が漢字だけでない語、読みが平仮名にできない語は捨てる。
    pub fn add(&mut self, surface: &str, reading: &str) {
        if self.error.is_some() || surface.is_empty() || !surface.chars().all(is_kanji) {
            return;
        }
        let reading = to_hiragana(reading);
        let Some(encoded) = encode(&reading) else {
            return;
        };
        let mut chars = surface.chars();
        match (chars.next(), chars.next()) {
            (Some(single), None) => self.chars.add(single, &reading),
            _ => self.error = self.words.push(&encoded).err(),
        }
    }

    /// 索引を作る。読みが大きすぎたときは `IndexError`（足した語を黙って捨てない）。
    pub fn build(self) -> Result<KanjiReadingIndex, IndexError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(KanjiReadingIndex {
            chars: self.chars,
            words: self.words.sorted()?,
        })
    }
}

/// 読みの索引を、読み込みのときに作れたか（アプリの記録には種類と数だけを残す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SplitKanjiIndexStatus {
    /// 作らなかった（採点できない設定。その処理を通さない）
    NotBuilt,
    /// 作った（語の読みの数と、読みのある漢字1字の数）
    Built { words: usize, chars: usize },
    /// 作れなかった（理由の種類だけを持つ。文は持たない）。読み込みは続け、その処理を通さない
    Failed(IndexFailure),
}

/// 索引を作れなかった理由の種類（記録に残すのは種類だけ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum IndexFailure {
    /// 辞書の語を読めなかった（`SudachiReading::for_each_entry` の失敗）
    EntriesUnreadable,
    /// 読みが大きすぎて索引にできなかった（`IndexError::TooLarge`）
    TooLarge,
}

impl From<IndexError> for IndexFailure {
    fn from(error: IndexError) -> Self {
        match error {
            IndexError::TooLarge => Self::TooLarge,
        }
    }
}

impl SplitKanjiIndexStatus {
    /// 記録に書く種類（`failed_entries_unreadable` / `failed_too_large` のように、作れなかった理由も種類で書く）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotBuilt => "not_built",
            Self::Built { .. } => "built",
            Self::Failed(IndexFailure::EntriesUnreadable) => "failed_entries_unreadable",
            Self::Failed(IndexFailure::TooLarge) => "failed_too_large",
        }
    }
}

/// 読みの索引（漢字1字の語の読みと数、漢字2字以上の語の読みの集まり）。作るのは `KanjiReadingIndexBuilder`。
#[derive(Debug, Default)]
pub struct KanjiReadingIndex {
    chars: CharReadings,
    words: PackedReadings,
}

impl KanjiReadingIndex {
    /// (表記, 読み（片仮名）) の並びから作る（試験と小さな辞書のため）。
    pub fn from_entries<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, IndexError> {
        let mut builder = KanjiReadingIndexBuilder::new();
        for (surface, reading) in entries {
            builder.add(surface, reading);
        }
        builder.build()
    }

    /// 漢字1字の語のうち、表記が `ch` の語の読み（平仮名）と語の数。辞書で最初に出てきた順。
    pub fn char_readings(&self, ch: char) -> &[(String, usize)] {
        self.chars.by_char.get(&ch).map_or(&[], Vec::as_slice)
    }

    /// `reading`（平仮名）が、漢字2字以上のどれかの語の読みか（Python の `acc in W`）。
    pub fn is_word(&self, reading: &str) -> bool {
        encode(reading).is_some_and(|key| self.words.contains(&key))
    }

    /// `reading`（平仮名）が、漢字2字以上のどれかの語の読みの頭（読みそのものより短い）か（Python の `p in P`）。
    pub fn is_word_prefix(&self, reading: &str) -> bool {
        encode(reading).is_some_and(|key| self.words.has_longer_with_prefix(&key))
    }

    /// `is_word` の、1バイトにした読み（`encode`）で引く形（読みを探すときに、文字列を作らないため）。
    pub(crate) fn is_word_key(&self, key: &[u8]) -> bool {
        !key.is_empty() && self.words.contains(key)
    }

    /// `is_word_prefix` の、1バイトにした読みで引く形。
    pub(crate) fn is_word_prefix_key(&self, key: &[u8]) -> bool {
        !key.is_empty() && self.words.has_longer_with_prefix(key)
    }

    /// 漢字2字以上の語の読みの数（重なりを除く）。
    pub fn word_count(&self) -> usize {
        self.words.len()
    }

    /// 読みのある漢字1字の数。
    pub fn char_count(&self) -> usize {
        self.chars.by_char.len()
    }

    /// 語の読みの集まりが持つメモリ（バイト。読みと位置の領域。漢字1字の読みは含めない）。
    pub fn word_bytes(&self) -> usize {
        self.words.bytes.capacity() + self.words.starts.capacity() * std::mem::size_of::<u32>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(entries: &[(&str, &str)]) -> KanjiReadingIndex {
        KanjiReadingIndex::from_entries(entries.iter().copied()).expect("索引")
    }

    #[test]
    fn single_kanji_entries_count_each_reading_and_longer_ones_form_the_word_set() {
        let index = index(&[
            ("十", "ジュウ"),
            ("十", "ジュウ"),
            ("十", "トオ"),
            ("十分", "ジュウブン"),
            ("十分", "ジップン"),
            ("充分", "ジュウブン"),
            // 漢字だけでない表記・平仮名にできない読みは捨てる
            ("十か", "ジュッカ"),
            ("分", "ブン1"),
            ("", "ア"),
        ]);
        assert_eq!(
            index.char_readings('十'),
            [("じゅう".to_string(), 2), ("とお".to_string(), 1)]
        );
        assert!(index.char_readings('分').is_empty());
        assert_eq!(
            (index.word_count(), index.char_count()),
            (2, 1),
            "同じ読みは1つにまとめる"
        );
        assert!(index.is_word("じゅうぶん") && index.is_word("じっぷん"));
        assert!(!index.is_word("じゅう") && !index.is_word("じゅうぶんな") && !index.is_word(""));
    }

    #[test]
    fn a_prefix_must_be_shorter_than_some_word_reading() {
        let index = index(&[("十分", "ジュウブン"), ("充分", "ジュウブン"), ("重", "ジュウ")]);
        for prefix in ["じ", "じゅ", "じゅう", "じゅうぶ"] {
            assert!(index.is_word_prefix(prefix), "{prefix}");
        }
        assert!(!index.is_word_prefix("じゅうぶん"), "語の読みそのものは頭ではない");
        assert!(!index.is_word_prefix("ぶん") && !index.is_word_prefix(""));
        assert!(!index.is_word_prefix("ジュウ"), "片仮名では引かない");
    }

    #[test]
    fn a_long_vowel_mark_is_kept_and_katakana_becomes_hiragana() {
        assert_eq!(to_hiragana("ヴァーチャル"), "ゔぁーちゃる");
        let index = index(&[("珈琲", "コーヒー")]);
        assert!(index.is_word("こーひー"));
        let key = encode("こーひー").expect("読み");
        assert_eq!(decode(&key), "こーひー");
        assert!(index.is_word_key(&key) && index.is_word_prefix_key(&key[..2]));
    }

    #[test]
    fn a_failed_index_logs_only_the_kind_of_reason() {
        assert_eq!(
            SplitKanjiIndexStatus::Failed(IndexFailure::EntriesUnreadable).as_str(),
            "failed_entries_unreadable"
        );
        assert_eq!(
            SplitKanjiIndexStatus::Failed(IndexError::TooLarge.into()).as_str(),
            "failed_too_large"
        );
        assert_eq!(SplitKanjiIndexStatus::Built { words: 1, chars: 1 }.as_str(), "built");
        assert_eq!(SplitKanjiIndexStatus::NotBuilt.as_str(), "not_built");
    }

    #[test]
    fn readings_are_sorted_in_character_order() {
        // 「ー」のバイトは平仮名の後（字の番号の順と同じ）。並べ替えた後も、どれも引ける
        let index = index(&[("甲乙", "ラー"), ("甲丙", "ラア"), ("甲丁", "アン"), ("乙丙", "ラシ")]);
        assert_eq!(index.word_count(), 4);
        for reading in ["らー", "らあ", "あん", "らし"] {
            assert!(index.is_word(reading), "{reading}");
        }
        assert!(index.is_word_prefix("ら") && !index.is_word_prefix("らー"));
    }
}
