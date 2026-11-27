//! 分け方の格子（Python の `romaji_full_segment._Lattice`）。位置を節点にし、辺は仮名の1単位・表の語・表にない英単語。
//!
//! 道の探し方は、後ろから表を埋める（再帰しない）。同じ読みになる道は1つ（費用の小さいほう、同じなら先に作ったほう）。
//! 2語以上の名前全体の辺（`names`）は `Mode::NamesFirst` でだけ使える（ほかの方法では費用が無限で、使わない）。

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use nogoji_core::ReadingError;

use super::chars::{is_alpha_word, lower, to_string, SPACE};
use super::guess::SpanMap;
use super::kana::{is_readable, romaji_edges, COST_NN_BEFORE_VOWEL};
use super::names::name_edges;
use super::segment::{ExtraWord, Piece, MIN_EXTRA_WORD_CHARS};
use super::table::EnglishTable;
use crate::romaji::ordered::OrderedMap;
use crate::zenz_text::to_katakana;

const COST_TABLE_WORD: f64 = 0.01;
const COST_EXTRA_WORD: f64 = 0.5;
const COST_FOLDED_CAPITAL: f64 = 1.0;
/// 「できるだけ仮名」「できるだけ英語」の道を探すときに、表の語の辺に足す費用
const COST_BIAS: f64 = 100.0;
const MAX_WORD_CHARS: usize = 20;
const HYPHEN: char = '-';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Ranked,
    KanaFirst,
    EnglishFirst,
    /// 2語以上の名前を残す道を探す方法（名前全体の辺は、語の数ごとに −`COST_BIAS`）
    NamesFirst,
}

/// 辺の番号: (始まりの位置, その位置の辺の中の番号)
type EdgeRef = (usize, usize);

pub(crate) struct Lattice<'a> {
    run: &'a [char],
    table: &'a EnglishTable,
    /// 頭の大文字を小文字として読む辺を作るか
    fold_capital: bool,
    /// 2語以上の名前の辺（始まり → 名前全体の単位）
    names: BTreeMap<usize, Vec<Piece>>,
    /// 固定する利用者の語の辺があるか（その始まりではこの辺だけ、範囲に重なるほかの辺は作らない）
    has_forced: bool,
    /// 表にない英単語の候補と、頭の大文字を小文字として読む辺の費用（(開始, 終わり, 英単語か) → 費用）
    special: HashMap<(usize, usize, bool), f64>,
    edges: Vec<Vec<Piece>>,
}

impl<'a> Lattice<'a> {
    /// `names` は2語以上の名前（打ち方 → 表記）。`forced` は固定する利用者の語の辺（始まり → 辺）。
    pub(crate) fn new(
        run: &'a [char],
        table: &'a EnglishTable,
        extra_word: ExtraWord,
        spans: &SpanMap,
        fold_capital: bool,
        names: &EnglishTable,
        forced: &BTreeMap<usize, Piece>,
    ) -> Result<Self, ReadingError> {
        let spans: Vec<((usize, usize), f64)> = spans
            .iter()
            .filter(|((a, b), _)| !table.contains(&to_string(&run[*a..*b])))
            .map(|(span, cost)| (*span, *cost))
            .collect();
        let mut lattice = Self {
            run,
            table,
            fold_capital,
            names: name_edges(run, names),
            has_forced: !forced.is_empty(),
            special: HashMap::new(),
            edges: Vec::with_capacity(run.len()),
        };
        for start in 0..run.len() {
            let edges = match forced.get(&start) {
                Some(piece) => vec![piece.clone()],
                // 重なる辺を捨てる前に作る（Python と同じく、捨てる辺の費用も覚える）
                None => lattice
                    .edges_at(start, &spans, extra_word)?
                    .into_iter()
                    .filter(|piece| !forced.values().any(|f| piece.start < f.end && f.start < piece.end))
                    .collect(),
            };
            lattice.edges.push(edges);
        }
        Ok(lattice)
    }

    fn edges_at(
        &mut self,
        start: usize,
        spans: &[((usize, usize), f64)],
        extra_word: ExtraWord,
    ) -> Result<Vec<Piece>, ReadingError> {
        let run = self.run;
        if run[start] == SPACE {
            return Ok(vec![Piece::mark(start, start + 1, SPACE.to_string())]);
        }
        let mut found: Vec<Piece> = romaji_edges(run, start)
            .into_iter()
            .map(|(end, kana)| Piece::new(start, end, kana, false))
            .collect();
        if start == 0 && run[0].is_uppercase() && self.fold_capital {
            // 頭の大文字を小文字として読む（Ashitaha → 明日は）
            let folded: Vec<char> = lower(&run[..1]).into_iter().chain(run[1..].iter().copied()).collect();
            for (end, kana) in romaji_edges(&folded, 0) {
                found.push(Piece::new(0, end, kana, false));
                self.special.insert((0, end, false), COST_FOLDED_CAPITAL);
            }
        }
        for &((span_start, end), cost) in spans {
            if span_start == start {
                found.push(Piece::new(start, end, to_string(&run[start..end]), true));
                self.special.insert((start, end, true), cost);
            }
        }
        for end in start + 1..=run.len().min(start + MAX_WORD_CHARS) {
            let word = to_string(&run[start..end]);
            if let Some(spelling) = self.table.get(&word) {
                found.push(Piece::new(start, end, spelling, true));
            } else if is_extra(&run[start..end], &word, extra_word)? {
                found.push(Piece::new(start, end, word, true));
            }
        }
        found.extend(self.names.get(&start).into_iter().flatten().cloned());
        Ok(found)
    }

    pub(crate) fn run(&self) -> &'a [char] {
        self.run
    }

    pub(crate) fn table(&self) -> &'a EnglishTable {
        self.table
    }

    /// 並びに2語以上の名前があるか。
    pub(crate) fn has_names(&self) -> bool {
        !self.names.is_empty()
    }

    /// 並びに固定する利用者の語があるか。
    pub(crate) fn has_forced(&self) -> bool {
        self.has_forced
    }

    /// 表の語の範囲のうち、両側が並びの端か空白のもの。
    pub(crate) fn penalised_spans(&self) -> Vec<(usize, usize)> {
        let run = self.run;
        let mut found = Vec::new();
        for start in 0..run.len() {
            for end in start + 1..=run.len().min(start + MAX_WORD_CHARS) {
                let left = start == 0 || run[start - 1] == SPACE;
                let right = end == run.len() || run[end] == SPACE;
                if left && right && self.table.contains(&to_string(&run[start..end])) {
                    found.push((start, end));
                }
            }
        }
        found
    }

    pub(crate) fn piece_cost(&self, piece: &Piece, mode: Mode) -> f64 {
        self.typed_cost(piece, mode).value()
    }

    /// 辺の費用。Python では nn の費用だけが int（`sum` の足し方が float と違うので区別する）。
    fn typed_cost(&self, piece: &Piece, mode: Mode) -> Cost {
        if piece.forced {
            // すべての道にあるので、費用は道の順に効かない（どの方法でも使える）
            return Cost::Float(COST_TABLE_WORD);
        }
        let run = self.run;
        let spaces = if piece.name {
            run[piece.start..piece.end].iter().filter(|&&ch| ch == SPACE).count()
        } else {
            0
        };
        if spaces > 0 {
            // 名前全体の辺（開いた後の名前の語には空白がない）
            let words = (spaces + 1) as f64;
            let cost = if mode == Mode::NamesFirst {
                COST_TABLE_WORD - COST_BIAS * words
            } else {
                f64::INFINITY
            };
            return Cost::Float(cost);
        }
        if let Some(&special) = self.special.get(&(piece.start, piece.end, piece.english)) {
            return Cost::Float(special);
        }
        if !piece.english {
            let nn = run[piece.start..piece.end] == ['n', 'n'];
            let before_pair = run.get(piece.end).is_some_and(|ch| "aiueoy".contains(*ch));
            return if nn && before_pair {
                Cost::Int(COST_NN_BEFORE_VOWEL)
            } else {
                Cost::Float(0.0)
            };
        }
        Cost::Float(self.english_cost(piece, mode))
    }

    fn english_cost(&self, piece: &Piece, mode: Mode) -> f64 {
        let run = self.run;
        if !self.table.contains(&to_string(&run[piece.start..piece.end])) {
            return COST_EXTRA_WORD;
        }
        let bias = match mode {
            Mode::KanaFirst => COST_BIAS,
            Mode::EnglishFirst => -COST_BIAS,
            Mode::Ranked | Mode::NamesFirst => 0.0,
        };
        COST_TABLE_WORD + bias
    }

    /// 道の費用（Mode::Ranked）。Python の `sum` と同じ足し方（`py_sum`）。
    pub(crate) fn path_cost(&self, pieces: &[Piece]) -> f64 {
        py_sum(pieces.iter().map(|piece| self.typed_cost(piece, Mode::Ranked)))
    }

    fn piece(&self, edge: EdgeRef) -> &Piece {
        &self.edges[edge.0][edge.1]
    }

    /// 道の読み（区切りの字を決めた後の `Segmentation::reading` と同じ）。
    fn reading_key(&self, path: &[EdgeRef]) -> String {
        let mut reading = String::new();
        for (index, &edge) in path.iter().enumerate() {
            let piece = self.piece(edge);
            if piece.mark {
                continue;
            }
            if piece.english {
                reading.push_str(&piece.output);
                continue;
            }
            let beside_english = (index > 0 && self.piece(path[index - 1]).english)
                || path.get(index + 1).is_some_and(|&next| self.piece(next).english);
            if !(self.run[piece.start..piece.end] == [HYPHEN] && beside_english) {
                reading.push_str(&to_katakana(&piece.output));
            }
        }
        reading
    }

    /// 費用の小さい道を最大 `limit` 件（同じ読みになる道は1つ）。後ろから表を埋める。
    pub(crate) fn paths(&self, mode: Mode, limit: usize) -> Vec<Vec<Piece>> {
        let run = self.run;
        let mut suffix: Vec<Vec<(f64, Vec<EdgeRef>)>> = vec![Vec::new(); run.len()];
        suffix.push(vec![(0.0, Vec::new())]);
        for start in (0..run.len()).rev() {
            let mut found: OrderedMap<String, (f64, Vec<EdgeRef>)> = OrderedMap::new();
            for (index, piece) in self.edges[start].iter().enumerate() {
                let cost = self.piece_cost(piece, mode);
                if cost == f64::INFINITY {
                    continue;
                }
                for (rest_cost, rest) in &suffix[piece.end] {
                    let mut path = Vec::with_capacity(rest.len() + 1);
                    path.push((start, index));
                    path.extend_from_slice(rest);
                    let key = self.reading_key(&path);
                    found.insert_if_cheaper(key, (cost + rest_cost, path), |item| item.0);
                }
            }
            let mut entries = found.into_values();
            entries.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
            entries.truncate(limit);
            suffix[start] = entries;
        }
        suffix
            .swap_remove(0)
            .into_iter()
            .map(|(_, path)| path.into_iter().map(|edge| self.piece(edge).clone()).collect())
            .collect()
    }
}

/// Python の数（費用は int か float）。
#[derive(Debug, Clone, Copy)]
enum Cost {
    Int(u32),
    Float(f64),
}

impl Cost {
    fn value(self) -> f64 {
        match self {
            Cost::Int(value) => f64::from(value),
            Cost::Float(value) => value,
        }
    }
}

/// Python 3.12 の組み込み `sum`（始まりは int の 0）と同じ結果。
///
/// 頭の int は int のまま足し、最初の float からは Neumaier の補正つきで足す（int は補正なしで足す）。
/// 最後に、補正が 0 でなく有限なら足す。単純に頭から足すと、最後の桁が Python と違うことがある。
fn py_sum(items: impl Iterator<Item = Cost>) -> f64 {
    let mut items = items.peekable();
    let mut integer: u64 = 0;
    while let Some(Cost::Int(value)) = items.peek() {
        integer += u64::from(*value);
        items.next();
    }
    let Some(first) = items.next() else {
        return integer as f64;
    };
    let mut total = integer as f64 + first.value();
    let mut compensation = 0.0_f64;
    for item in items {
        match item {
            Cost::Int(value) => total += f64::from(value),
            Cost::Float(x) => {
                let sum = total + x;
                if total.abs() >= x.abs() {
                    compensation += (total - sum) + x;
                } else {
                    compensation += (x - sum) + total;
                }
                total = sum;
            }
        }
    }
    if compensation != 0.0 && compensation.is_finite() {
        total += compensation;
    }
    total
}

/// 表にない英単語として使うか: `MIN_EXTRA_WORD_CHARS` 字以上の英字だけの語で、ローマ字として読めず、extra_word が認めるもの。
fn is_extra(chars: &[char], word: &str, extra_word: ExtraWord) -> Result<bool, ReadingError> {
    let Some(extra) = extra_word else {
        return Ok(false);
    };
    if chars.len() < MIN_EXTRA_WORD_CHARS || !is_alpha_word(chars) || is_readable(chars) {
        return Ok(false);
    }
    extra(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py_sum_compensates_like_python() {
        let a = 0.30000000000000004;
        let costs = [a, 0.0, a, 0.0, a, 0.0, 0.7000000000000001, 0.0, a];
        // Python 3.12: sum([...]) == 1.9000000000000004（頭から足すと 1.9000000000000001）
        assert_eq!(py_sum(costs.iter().map(|&c| Cost::Float(c))), 1.9000000000000004);
        assert_eq!(py_sum([Cost::Int(1), Cost::Int(1)].into_iter()), 2.0);
        assert_eq!(py_sum(std::iter::empty()), 0.0);
    }
}
