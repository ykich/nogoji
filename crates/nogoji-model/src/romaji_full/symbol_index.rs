//! 記号の名前の打ち方（next.js・c++）を、長さで引けるようにしたもの。語ごとに全部の鍵を見ないため（利用者の記号の
//! 名前は 2000 語まで入る）。結果は、鍵を1つずつ `starts_with` で見るのと同じ。

use std::collections::{BTreeSet, HashSet};
use std::sync::OnceLock;

use super::sections::bundled_sections;
use super::table::EnglishTable;

/// 記号の名前の打ち方（小文字）の集まり。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolNames {
    keys: HashSet<Vec<char>>,
    /// 鍵の長さ（長い順）
    sizes: Vec<usize>,
}

impl SymbolNames {
    pub fn new<'k>(keys: impl IntoIterator<Item = &'k str>) -> Self {
        let keys: HashSet<Vec<char>> = keys.into_iter().map(|key| key.chars().collect()).collect();
        let sizes: BTreeSet<usize> = keys.iter().map(Vec::len).collect();
        Self {
            keys,
            sizes: sizes.into_iter().rev().collect(),
        }
    }

    /// 表（打ち方 → 表記）の打ち方から作る。
    pub fn from_table(table: &EnglishTable) -> Self {
        Self::new(table.entries().map(|(key, _)| key))
    }

    /// 鍵そのものがあるか。
    pub fn contains(&self, key: &str) -> bool {
        self.keys.contains(&key.chars().collect::<Vec<char>>())
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// `lowered` の頭にある鍵の長さ（長い順。鍵が `lowered` そのものも含む）。
    pub fn prefix_lengths<'s>(&'s self, lowered: &'s [char]) -> impl Iterator<Item = usize> + 's {
        self.sizes
            .iter()
            .copied()
            .filter(move |&size| lowered.get(..size).is_some_and(|prefix| self.keys.contains(prefix)))
    }

    /// `lowered` が鍵のどれかで始まるか。
    pub fn starts_any(&self, lowered: &[char]) -> bool {
        self.prefix_lengths(lowered).next().is_some()
    }
}

/// 同梱の表の「記号」の節の打ち方。
pub fn bundled_symbol_names() -> &'static SymbolNames {
    static NAMES: OnceLock<SymbolNames> = OnceLock::new();
    NAMES.get_or_init(|| SymbolNames::from_table(&bundled_sections().symbol_names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romaji_full::chars::{lower, to_chars};

    /// 鍵を1つずつ見るやり方と同じ答え。
    #[test]
    fn prefixes_match_a_linear_scan() {
        let table = &bundled_sections().symbol_names;
        let names = bundled_symbol_names();
        for word in [
            "next.js",
            "next.jsde",
            "Node.JS",
            "c++kara",
            "gpt-4owa",
            "nextjs",
            "",
            "n",
            "ｎext.js",
            "İx",
        ] {
            let lowered = lower(&to_chars(word));
            let mut linear: Vec<usize> = table
                .entries()
                .filter(|(key, _)| lowered.starts_with(&to_chars(key)))
                .map(|(key, _)| key.chars().count())
                .collect();
            linear.sort_unstable_by(|a, b| b.cmp(a));
            linear.dedup();
            assert_eq!(names.prefix_lengths(&lowered).collect::<Vec<_>>(), linear, "{word}");
            assert_eq!(names.starts_any(&lowered), !linear.is_empty(), "{word}");
        }
        assert!(SymbolNames::default().is_empty() && !names.is_empty());
    }
}
