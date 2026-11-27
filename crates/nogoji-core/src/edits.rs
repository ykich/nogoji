//! 変更の取り出しと、モデルの出力の後始末。Python の `scoring` の該当部分と同じ結果を出す。

use crate::difflib::{opcodes, Opcode, Tag};
use crate::pytext::{is_space, strip, to_chars, to_string};
use crate::text::{Edit, Span};

const CODE_FENCE: [char; 3] = ['`', '`', '`'];
/// 元の文の前後に、合わせてこの文字数以上が付け足されていたら「前置き・後書き付き」とみなす。
pub const WRAPPED_MIN_EXTRA_CHARS: usize = 8;

/// 共通の先頭と末尾を外してから比べた違い。(before 側の範囲, after 側の範囲) の並び。
pub(crate) fn diff_spans(before: &[char], after: &[char]) -> Vec<(Span, Span)> {
    let limit = before.len().min(after.len());
    let head = (0..limit).find(|&index| before[index] != after[index]).unwrap_or(limit);
    let tail = (0..limit - head)
        .find(|&offset| before[before.len() - 1 - offset] != after[after.len() - 1 - offset])
        .unwrap_or(limit - head);
    let (core_before, core_after) = (&before[head..before.len() - tail], &after[head..after.len() - tail]);
    opcodes(core_before, core_after)
        .into_iter()
        .filter(|op| op.tag != Tag::Equal)
        .map(|op| {
            (
                Span::new(op.i1 + head, op.i2 + head),
                Span::new(op.j1 + head, op.j2 + head),
            )
        })
        .collect()
}

pub(crate) fn changes_chars(before: &[char], after: &[char]) -> Vec<Edit> {
    diff_spans(before, after)
        .into_iter()
        .map(|(from, to)| Edit::new(from.start, from.end, to_string(&after[to.start..to.end])))
        .collect()
}

/// `before` を `after` にする変更を、位置の順に返す。位置の単位は文字（Unicode スカラー値）。
///
/// 共通の先頭と末尾を先に外すので、同じ文字が続く箇所でも1か所の置き換えが挿入と削除に割れにくい。
pub fn changes(before: &str, after: &str) -> Vec<Edit> {
    changes_chars(&to_chars(before), &to_chars(after))
}

/// モデルが落としがちな先頭・末尾の空白を、元の文に合わせて戻す。
pub(crate) fn restore_outer_whitespace(source: &[char], output: &[char]) -> Vec<char> {
    let body = strip(source);
    if body.is_empty() {
        return output.to_vec();
    }
    let leading = source.iter().take_while(|&&ch| is_space(ch)).count();
    let mut restored = source[..leading].to_vec();
    restored.extend_from_slice(strip(output));
    restored.extend_from_slice(&source[leading + body.len()..]);
    restored
}

/// 空白以外の文字の並びと、各文字の直前にあった空白の一覧（長さは「空白以外の文字数 + 1」）。
fn split_whitespace(chars: &[char]) -> (Vec<char>, Vec<Vec<char>>) {
    let mut solid = Vec::new();
    let mut gaps = Vec::new();
    let mut gap = Vec::new();
    for &ch in chars {
        if is_space(ch) {
            gap.push(ch);
        } else {
            solid.push(ch);
            gaps.push(std::mem::take(&mut gap));
        }
    }
    gaps.push(gap);
    (solid, gaps)
}

/// 空白を除いた文字列どうしの違い1つを、元の文の空白を残したまま書き出す。
fn write_opcode(
    op: &Opcode,
    source: &[char],
    written: &[char],
    gaps: &mut [Vec<char>],
    out: &mut Vec<char>,
    after_space: bool,
) {
    match op.tag {
        Tag::Equal => {
            for index in op.i1..op.i2 {
                out.extend_from_slice(&gaps[index]);
                out.push(source[index]);
            }
        }
        // 出力で「空白の直後」に書き足された文字は、元の文でも空白の後ろに置く
        Tag::Insert if after_space => {
            out.append(&mut gaps[op.i1]);
            out.extend_from_slice(written);
        }
        Tag::Insert => out.extend_from_slice(written),
        Tag::Replace | Tag::Delete => {
            out.extend_from_slice(&gaps[op.i1]);
            out.extend_from_slice(written);
            for gap in &gaps[op.i1 + 1..op.i2] {
                out.extend_from_slice(gap);
            }
        }
    }
}

/// 空白や改行だけを足し引きした変更を、元に戻す。
///
/// 空白を除いた文字列どうしを比べ、空白以外の変更だけを元の文に当てはめる。
/// 元の文の空白はすべて残し、出力側の空白は使わない。
pub(crate) fn revert_whitespace_edits(source: &[char], output: &[char]) -> Vec<char> {
    let (source_chars, mut gaps) = split_whitespace(source);
    let (output_chars, output_gaps) = split_whitespace(output);
    let mut out = Vec::with_capacity(source.len());
    for op in opcodes(&source_chars, &output_chars) {
        let after_space = !output_gaps[op.j1].is_empty() && output_gaps[op.j2].is_empty();
        write_opcode(
            &op,
            &source_chars,
            &output_chars[op.j1..op.j2],
            &mut gaps,
            &mut out,
            after_space,
        );
    }
    if let Some(last) = gaps.last() {
        out.extend_from_slice(last);
    }
    out
}

fn contains(haystack: &[char], needle: &[char]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|window| window == needle)
}

/// 出力に前置きやコードブロックが付け足されているか（採点の `is_wrapped` と同じ基準）。
///
/// - 元の文がコードブロックで始まらないのに、出力がコードブロックで始まる
/// - 出力が元の文を丸ごと含み、その前後に合わせて `WRAPPED_MIN_EXTRA_CHARS` 文字以上が足されている
pub(crate) fn is_wrapped(source: &[char], output: &[char]) -> bool {
    let (body, answer) = (strip(output), strip(source));
    if body.starts_with(&CODE_FENCE) && !answer.starts_with(&CODE_FENCE) {
        return true;
    }
    !answer.is_empty() && contains(body, answer) && body.len() - answer.len() >= WRAPPED_MIN_EXTRA_CHARS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revert(source: &str, output: &str) -> String {
        to_string(&revert_whitespace_edits(&to_chars(source), &to_chars(output)))
    }

    #[test]
    fn changes_report_character_positions() {
        assert_eq!(changes("😀こんにちわ", "😀こんにちは"), vec![Edit::new(5, 6, "は")]);
        assert_eq!(changes("同じ文", "同じ文"), vec![]);
    }

    #[test]
    fn repeated_characters_stay_one_replacement() {
        // 共通の先頭と末尾を先に外すので、挿入と削除に割れない
        assert_eq!(changes("ええ、ええよ", "ええ、いいよ"), vec![Edit::new(3, 5, "いい")]);
    }

    #[test]
    fn insertion_and_deletion_have_empty_sides() {
        assert_eq!(
            changes("ありがとございます", "ありがとうございます"),
            vec![Edit::new(4, 4, "う")]
        );
        assert_eq!(changes("よろしくくお願い", "よろしくお願い"), vec![Edit::new(4, 5, "")]);
    }

    #[test]
    fn outer_whitespace_comes_from_the_source() {
        let restored = restore_outer_whitespace(&to_chars("  ねこ\n"), &to_chars("ねこ。 "));
        assert_eq!(to_string(&restored), "  ねこ。\n");
        let blank_source = restore_outer_whitespace(&to_chars(" \n"), &to_chars(" いぬ "));
        assert_eq!(to_string(&blank_source), " いぬ ");
    }

    #[test]
    fn whitespace_only_changes_are_reverted_but_other_edits_survive() {
        assert_eq!(revert("3時に 会う", "3 時に会う"), "3時に 会う");
        assert_eq!(revert("版は v2 てす", "版は v2です"), "版は v2 です");
        assert_eq!(revert("一行目\n二行目", "一行目 二行目！"), "一行目\n二行目！");
    }

    #[test]
    fn wrapped_means_new_code_fence_or_long_addition_around_the_source() {
        let source = to_chars("こんにちは");
        assert!(is_wrapped(&source, &to_chars("```\nこんにちは\n```")));
        assert!(is_wrapped(&source, &to_chars("修正した文です：こんにちは")));
        assert!(!is_wrapped(&source, &to_chars("こんにちは。")));
        assert!(!is_wrapped(&to_chars("```a```"), &to_chars("```a```")));
    }
}
