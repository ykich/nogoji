//! 入れた順を覚える辞書（Python の dict と同じ並び）。
//!
//! Python の参照実装は、候補を dict に入れた順で並べ、同じ鍵の値を入れ替えても位置は変えない。
//! 同点のときの選び方がこの並びで決まるので、結果を Python と同じにするために同じ動きにする。

use std::collections::HashMap;
use std::hash::Hash;

#[derive(Debug, Clone)]
pub(crate) struct OrderedMap<K, V> {
    index: HashMap<K, usize>,
    entries: Vec<(K, V)>,
}

impl<K: Eq + Hash + Clone, V> OrderedMap<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            index: HashMap::new(),
            entries: Vec::new(),
        }
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.index.get(key).map(|&position| &self.entries[position].1)
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.index.contains_key(key)
    }

    /// 入れる。すでにある鍵なら値だけを入れ替え、位置は変えない（Python の `d[k] = v`）。
    pub(crate) fn insert(&mut self, key: K, value: V) {
        match self.index.get(&key) {
            Some(&position) => self.entries[position].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    /// `value` の点数が今の値より小さいとき（または鍵がないとき）だけ入れる。
    pub(crate) fn insert_if_cheaper(&mut self, key: K, value: V, cost: impl Fn(&V) -> f64) -> bool {
        let cheaper = self.get(&key).map_or(true, |current| cost(&value) < cost(current));
        if cheaper {
            self.insert(key, value);
        }
        cheaper
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, value)| value)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    pub(crate) fn into_values(self) -> Vec<V> {
        self.entries.into_iter().map(|(_, value)| value).collect()
    }

    pub(crate) fn into_entries(self) -> Vec<(K, V)> {
        self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_value_keeps_its_position() {
        let mut map = OrderedMap::new();
        map.insert("a", 1);
        map.insert("b", 2);
        map.insert("a", 3);
        assert_eq!(map.into_entries(), vec![("a", 3), ("b", 2)]);
    }

    #[test]
    fn insert_if_cheaper_keeps_the_first_on_ties() {
        let mut map = OrderedMap::new();
        assert!(map.insert_if_cheaper("k", (1.0, "first"), |v| v.0));
        assert!(!map.insert_if_cheaper("k", (1.0, "second"), |v| v.0));
        assert!(map.insert_if_cheaper("k", (0.5, "third"), |v| v.0));
        assert_eq!(map.get(&"k"), Some(&(0.5, "third")));
    }
}
