//! QWERTY の隣のキー。Python の `typo_inject.ADJACENT_KEYS` と同じ表（並び順も同じ）。

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

const TOP_ROW: &str = "qwertyuiop";
const HOME_ROW: &str = "asdfghjkl";
const BOTTOM_ROW: &str = "zxcvbnm";
/// 下の段のキーが接する、上の段のキーの数（同じ位置とその右）
const UPPER_NEIGHBOURS: usize = 2;

fn build() -> HashMap<char, String> {
    let mut pairs: BTreeSet<(char, char)> = BTreeSet::new();
    for row in [TOP_ROW, HOME_ROW, BOTTOM_ROW] {
        let keys: Vec<char> = row.chars().collect();
        pairs.extend(keys.windows(2).map(|pair| (pair[0], pair[1])));
    }
    // 下の段のキーは、上の段の同じ位置とその右のキーの間にある
    for (upper, lower) in [(TOP_ROW, HOME_ROW), (HOME_ROW, BOTTOM_ROW)] {
        let upper: Vec<char> = upper.chars().collect();
        for (index, key) in lower.chars().enumerate() {
            let end = (index + UPPER_NEIGHBOURS).min(upper.len());
            pairs.extend(upper[index..end].iter().map(|&neighbour| (key, neighbour)));
        }
    }
    let mut adjacent: HashMap<char, String> = HashMap::new();
    for (first, second) in pairs {
        adjacent.entry(first).or_default().push(second);
        adjacent.entry(second).or_default().push(first);
    }
    adjacent
}

/// キー → 隣のキー（左右と、斜め上・斜め下）。
pub fn adjacent_keys() -> &'static HashMap<char, String> {
    static TABLE: OnceLock<HashMap<char, String>> = OnceLock::new();
    TABLE.get_or_init(build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_include_left_right_and_diagonals() {
        let s = adjacent_keys().get(&'s').cloned().unwrap_or_default();
        for key in ['a', 'd', 'w', 'e', 'z', 'x'] {
            assert!(s.contains(key), "{key}");
        }
        assert!(!s.contains('q'));
    }
}
