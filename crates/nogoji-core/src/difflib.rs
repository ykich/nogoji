//! Python の `difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes()` と同じ結果を出す。
//!
//! Python 側は、すべての呼び出しで `autojunk=False`・`isjunk=None` を渡している。
//! そのため「200 個を超える列で、よく出る要素を無視する」処理（autojunk）は働かない。ここでも実装しない。
//! 同じ長さの一致が複数あるときの選び方（a の中で最も前、その中で b の中で最も前）も CPython に合わせる。

use std::collections::HashMap;
use std::hash::Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Equal,
    Replace,
    Delete,
    Insert,
}

impl Tag {
    /// difflib と同じ名前。
    pub fn as_str(self) -> &'static str {
        match self {
            Tag::Equal => "equal",
            Tag::Replace => "replace",
            Tag::Delete => "delete",
            Tag::Insert => "insert",
        }
    }
}

/// `a[i1..i2]` を `b[j1..j2]` にする操作。位置は要素の番号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opcode {
    pub tag: Tag,
    pub i1: usize,
    pub i2: usize,
    pub j1: usize,
    pub j2: usize,
}

/// 一致している区間（a の開始、b の開始、長さ）。
type Block = (usize, usize, usize);
/// 調べる範囲（a の開始・終了、b の開始・終了）。
type Window = (usize, usize, usize, usize);

struct Matcher<'a, T> {
    a: &'a [T],
    b: &'a [T],
    /// b の要素 → その要素が出てくる位置（昇順）
    positions: HashMap<&'a T, Vec<usize>>,
    /// 直前の行・今の行の「b[j] で終わる一致の長さ」。添字は j + 1（j - 1 を引けるように 1 つずらす）
    previous: Vec<usize>,
    current: Vec<usize>,
    previous_touched: Vec<usize>,
    current_touched: Vec<usize>,
}

impl<'a, T: Eq + Hash> Matcher<'a, T> {
    fn new(a: &'a [T], b: &'a [T]) -> Self {
        let mut positions: HashMap<&T, Vec<usize>> = HashMap::new();
        for (index, item) in b.iter().enumerate() {
            positions.entry(item).or_default().push(index);
        }
        Self {
            a,
            b,
            positions,
            previous: vec![0; b.len() + 1],
            current: vec![0; b.len() + 1],
            previous_touched: Vec::new(),
            current_touched: Vec::new(),
        }
    }

    /// 今の行を「直前の行」にして、次の行のために作業領域を空にする。
    fn advance_row(&mut self) {
        for &index in &self.previous_touched {
            self.previous[index] = 0;
        }
        self.previous_touched.clear();
        std::mem::swap(&mut self.previous, &mut self.current);
        std::mem::swap(&mut self.previous_touched, &mut self.current_touched);
    }

    /// CPython の `find_longest_match`（junk なし）。
    fn find_longest_match(&mut self, (alo, ahi, blo, bhi): Window) -> Block {
        let (a, b) = (self.a, self.b);
        let (mut best_i, mut best_j, mut best_size) = (alo, blo, 0);
        for (i, item) in a.iter().enumerate().take(ahi).skip(alo) {
            if let Some(found) = self.positions.get(item) {
                let first = found.partition_point(|&j| j < blo);
                for &j in found[first..].iter().take_while(|&&j| j < bhi) {
                    let length = self.previous[j] + 1;
                    self.current[j + 1] = length;
                    self.current_touched.push(j + 1);
                    if length > best_size {
                        (best_i, best_j, best_size) = (i + 1 - length, j + 1 - length, length);
                    }
                }
            }
            self.advance_row();
        }
        self.advance_row();
        self.advance_row();
        while best_i > alo && best_j > blo && a[best_i - 1] == b[best_j - 1] {
            (best_i, best_j, best_size) = (best_i - 1, best_j - 1, best_size + 1);
        }
        while best_i + best_size < ahi && best_j + best_size < bhi && a[best_i + best_size] == b[best_j + best_size] {
            best_size += 1;
        }
        (best_i, best_j, best_size)
    }

    /// CPython の `get_matching_blocks`。最後に長さ 0 の番兵を付ける。
    fn matching_blocks(&mut self) -> Vec<Block> {
        let mut queue: Vec<Window> = vec![(0, self.a.len(), 0, self.b.len())];
        let mut blocks: Vec<Block> = Vec::new();
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, size) = self.find_longest_match((alo, ahi, blo, bhi));
            if size == 0 {
                continue;
            }
            blocks.push((i, j, size));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + size < ahi && j + size < bhi {
                queue.push((i + size, ahi, j + size, bhi));
            }
        }
        blocks.sort_unstable();
        let mut merged = merge_adjacent(&blocks);
        merged.push((self.a.len(), self.b.len(), 0));
        merged
    }
}

/// 隣り合う一致をつなげる。
fn merge_adjacent(blocks: &[Block]) -> Vec<Block> {
    let mut merged: Vec<Block> = Vec::new();
    let (mut i1, mut j1, mut k1) = (0, 0, 0);
    for &(i2, j2, k2) in blocks {
        if i1 + k1 == i2 && j1 + k1 == j2 {
            k1 += k2;
        } else {
            if k1 > 0 {
                merged.push((i1, j1, k1));
            }
            (i1, j1, k1) = (i2, j2, k2);
        }
    }
    if k1 > 0 {
        merged.push((i1, j1, k1));
    }
    merged
}

/// `a` を `b` にする操作の並び（difflib の `get_opcodes` と同じ）。
pub fn opcodes<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<Opcode> {
    let mut answer = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (ai, bj, size) in Matcher::new(a, b).matching_blocks() {
        let tag = match (i < ai, j < bj) {
            (true, true) => Some(Tag::Replace),
            (true, false) => Some(Tag::Delete),
            (false, true) => Some(Tag::Insert),
            (false, false) => None,
        };
        if let Some(tag) = tag {
            answer.push(Opcode {
                tag,
                i1: i,
                i2: ai,
                j1: j,
                j2: bj,
            });
        }
        (i, j) = (ai + size, bj + size);
        if size > 0 {
            answer.push(Opcode {
                tag: Tag::Equal,
                i1: ai,
                i2: i,
                j1: bj,
                j2: j,
            });
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &str, b: &str) -> Vec<(&'static str, usize, usize, usize, usize)> {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        opcodes(&a, &b)
            .iter()
            .map(|op| (op.tag.as_str(), op.i1, op.i2, op.j1, op.j2))
            .collect()
    }

    #[test]
    fn identical_sequences_are_one_equal_block() {
        assert_eq!(run("ねこ", "ねこ"), vec![("equal", 0, 2, 0, 2)]);
        assert_eq!(run("", ""), vec![]);
    }

    #[test]
    fn python_docs_example() {
        // difflib の説明にある例: "qabxcd" → "abycdf"
        assert_eq!(
            run("qabxcd", "abycdf"),
            vec![
                ("delete", 0, 1, 0, 0),
                ("equal", 1, 3, 0, 2),
                ("replace", 3, 4, 2, 3),
                ("equal", 4, 6, 3, 5),
                ("insert", 6, 6, 5, 6),
            ]
        );
    }

    #[test]
    fn ties_pick_the_earliest_block_in_a_then_b() {
        // 長さ1の一致が複数あるとき、a の先頭側・b の先頭側を選ぶ
        assert_eq!(
            run("ab", "ba"),
            vec![("insert", 0, 0, 0, 1), ("equal", 0, 1, 1, 2), ("delete", 1, 2, 2, 2)]
        );
    }

    #[test]
    fn empty_side_is_pure_insert_or_delete() {
        assert_eq!(run("", "あ"), vec![("insert", 0, 0, 0, 1)]);
        assert_eq!(run("あ", ""), vec![("delete", 0, 1, 0, 0)]);
    }
}
