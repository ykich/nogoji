//! 置き換えの前の文の範囲を、置き換えの後の文の範囲に移す（段階をまたいで、直した所を守るため）。

use nogoji_core::Span;

/// 置き換え1つ: 前の文の [start, end) を、`after_chars` 字に置き換えた。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replacement {
    pub start: usize,
    pub end: usize,
    pub after_chars: usize,
}

#[derive(Clone, Copy)]
enum Side {
    Start,
    End,
}

/// 範囲を、置き換え（位置の順で、重ならないもの）の後の文に移す。範囲の端が置き換えの中にあれば、
/// 範囲を広げて置き換えの後の文字列を含める（守る範囲を狭めない）。
pub fn map_spans(spans: &[Span], replacements: &[Replacement]) -> Vec<Span> {
    spans
        .iter()
        .map(|span| {
            let start = map_position(span.start, replacements, Side::Start);
            let end = map_position(span.end, replacements, Side::End).max(start);
            Span::new(start, end)
        })
        .collect()
}

fn map_position(position: usize, replacements: &[Replacement], side: Side) -> usize {
    let mut shift: isize = 0;
    for r in replacements {
        if r.end <= position {
            shift += r.after_chars as isize - (r.end - r.start) as isize;
            continue;
        }
        if r.start < position {
            let mapped = r.start.saturating_add_signed(shift);
            return match side {
                Side::Start => mapped,
                Side::End => mapped + r.after_chars,
            };
        }
        break;
    }
    position.saturating_add_signed(shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: usize, end: usize, after_chars: usize) -> Replacement {
        Replacement {
            start,
            end,
            after_chars,
        }
    }

    #[test]
    fn spans_move_by_earlier_replacements_and_widen_over_overlaps() {
        // 「明日は休みです」の 0..5 を守る。2..3 を 2 字に、6..7 を 0 字にした
        let spans = [Span::new(0, 5), Span::new(6, 7)];
        let mapped = map_spans(&spans, &[r(2, 3, 2), r(6, 7, 0)]);
        assert_eq!(mapped, vec![Span::new(0, 6), Span::new(7, 7)]);
        // 端が置き換えの中にあれば、置き換えの後の字を含める
        assert_eq!(
            map_spans(&[Span::new(3, 8)], &[r(1, 4, 1), r(7, 9, 3)]),
            vec![Span::new(1, 8)]
        );
        assert_eq!(map_spans(&[Span::new(4, 6)], &[]), vec![Span::new(4, 6)]);
    }
}
