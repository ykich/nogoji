//! 候補が文全体をどう変えるかを、文全体を組み立てずに扱う。
//!
//! Python の参照実装は、候補ごとに置き換え後の文全体（replaced）を作り、それを辞書の鍵と並べ替えの鍵に使う。
//! ここでは、元の文との違いだけ（`ChangeKey`）を鍵にし、並べ替えは文全体を組み立てずに字の並びで比べる。
//! 置き換え後の文どうしが同じなら `ChangeKey` も同じなので、同じ候補が残り、並びも同じになる。

use std::cmp::Ordering;

/// 置き換え後の文と元の文の違い（共通の先頭と末尾を除いた、元の文の [start, end) と、そこに入る文字列）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeKey {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl ChangeKey {
    /// 元の文と同じ（何も変えない）か。
    pub fn is_unchanged(&self) -> bool {
        self.start == self.end && self.text.is_empty()
    }
}

/// 元の文 `chars` の [start, end) を `kana` に置き換えた文（字の並び）。
fn replaced_iter<'a>(chars: &'a [char], start: usize, end: usize, kana: &'a [char]) -> impl Iterator<Item = char> + 'a {
    chars[..start].iter().chain(kana).chain(&chars[end..]).copied()
}

/// 元の文の [start, end) を `kana` に置き換えたときの違い。
pub fn change_key(chars: &[char], start: usize, end: usize, kana: &[char]) -> ChangeKey {
    let new_len = chars.len() - (end - start) + kana.len();
    // 共通の先頭: 窓の前は必ず同じ。窓の中からは字を比べる
    let head = start
        + replaced_iter(chars, start, end, kana)
            .skip(start)
            .zip(chars[start..].iter())
            .take_while(|(a, b)| a == *b)
            .count();
    let limit = new_len.min(chars.len()) - head;
    let tail = new_chars_rev(chars, start, end, kana)
        .zip(chars.iter().rev())
        .take(limit)
        .take_while(|(a, b)| a == *b)
        .count();
    let text: String = replaced_iter(chars, start, end, kana)
        .skip(head)
        .take(new_len - head - tail)
        .collect();
    ChangeKey {
        start: head,
        end: chars.len() - tail,
        text,
    }
}

fn new_chars_rev<'a>(chars: &'a [char], start: usize, end: usize, kana: &'a [char]) -> impl Iterator<Item = char> + 'a {
    chars[end..]
        .iter()
        .rev()
        .chain(kana.iter().rev())
        .chain(chars[..start].iter().rev())
        .copied()
}

/// 置き換え後の文どうしを、文全体を組み立てずに比べる（Python の文字列の比較と同じ順）。
pub fn compare_replaced(chars: &[char], a: (usize, usize, &[char]), b: (usize, usize, &[char])) -> Ordering {
    replaced_iter(chars, a.0, a.1, a.2).cmp(replaced_iter(chars, b.0, b.1, b.2))
}

/// 置き換え後の文全体（記録・表示用）。
pub fn replaced_text(chars: &[char], start: usize, end: usize, kana: &[char]) -> String {
    replaced_iter(chars, start, end, kana).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn different_windows_that_give_the_same_text_have_the_same_key() {
        // 「パソkン」の k だけを「コ」にするのと、パソkン 全体を「パソコン」にするのは、同じ文になる
        let text = c("新しいパソkンを買う。");
        let narrow = change_key(&text, 5, 6, &c("コ"));
        let wide = change_key(&text, 3, 7, &c("パソコン"));
        assert_eq!(narrow, wide);
        assert_eq!(
            narrow,
            ChangeKey {
                start: 5,
                end: 6,
                text: "コ".into()
            }
        );
    }

    #[test]
    fn an_unchanged_window_has_an_empty_key() {
        let text = c("あいう");
        assert!(change_key(&text, 1, 2, &c("い")).is_unchanged());
        assert!(!change_key(&text, 1, 2, &c("か")).is_unchanged());
    }

    #[test]
    fn insertions_and_deletions_keep_a_minimal_range() {
        let text = c("ああい");
        // 「あ」を1つ消す（どちらの「あ」かは決まらないが、範囲は1字）
        let deleted = change_key(&text, 0, 2, &c("あ"));
        assert_eq!(deleted.end - deleted.start, 1);
        assert!(deleted.text.is_empty());
        assert_eq!(replaced_text(&text, 0, 2, &c("あ")), "あい");
    }

    #[test]
    fn comparison_matches_comparing_the_whole_strings() {
        let text = c("今日はさmくて眠い。");
        let cases = [(4, 5, c("む")), (3, 6, c("さまく")), (4, 5, c("ま")), (3, 5, c("さ"))];
        for a in &cases {
            for b in &cases {
                let whole = replaced_text(&text, a.0, a.1, &a.2).cmp(&replaced_text(&text, b.0, b.1, &b.2));
                assert_eq!(compare_replaced(&text, (a.0, a.1, &a.2), (b.0, b.1, &b.2)), whole);
            }
        }
    }
}
