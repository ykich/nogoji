//! 怪しい範囲（日本語にくっついた英字）の検出と、英字の並びの分け方。Python の `romaji_fix` の 1 と同じ。

use nogoji_core::{overlaps_any, protected_spans, Span};

use super::kana::ime_convert;
use crate::zenz_text::{is_japanese, is_latin};

/// 片仮名（長音記号は含めない。平仮名に直すときに使う範囲）
const KATAKANA_RANGE: (char, char) = ('ァ', 'ヶ');
const HIRAGANA_OFFSET: u32 = 0x60;
/// 全角の英字 → 半角の英字
const FULLWIDTH_OFFSET: u32 = 0xFEE0;
/// 英単語として残す部分の最短の長さ（小文字だけの並びのとき）
pub const MIN_CORE_CHARS: usize = 2;
/// 小文字だけでこの字数以上、打ったままで仮名になる並びは、ローマ字で書いた語（sushi など）とみなして触らない
pub const ROMAJI_WORD_MIN_CHARS: usize = 4;
/// 残す英単語の前後の、打ち間違いの部分の最長
pub const MAX_AFFIX_CHARS: usize = 4;

/// 英字の並びの分け方（打ち間違いの前部分, 英単語として残す部分, 打ち間違いの後部分）。
pub type Split = (String, String, String);

pub fn is_katakana(ch: char) -> bool {
    KATAKANA_RANGE.0 <= ch && ch <= KATAKANA_RANGE.1
}

pub fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if is_katakana(ch) {
                char::from_u32(u32::from(ch) - HIRAGANA_OFFSET).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// 全角の英字を半角にする（1字は1字のまま。位置がずれない）。
pub fn to_ascii_letters(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if is_latin(ch) && !ch.is_ascii() {
                char::from_u32(u32::from(ch) - FULLWIDTH_OFFSET).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// 英字（半角・全角）が続く範囲。
pub fn latin_runs(chars: &[char]) -> Vec<Span> {
    let mut runs = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if !is_latin(chars[position]) {
            position += 1;
            continue;
        }
        let end = (position..chars.len())
            .find(|&i| !is_latin(chars[i]))
            .unwrap_or(chars.len());
        runs.push(Span::new(position, end));
        position = end;
    }
    runs
}

/// 小文字を含む英字の並びで、仮名・漢字に空白なしで接しているもの。URL・コードの中は除く。
///
/// 段階1 の `stray_latin_spans` と違い、大文字を含む並び（Slackni）も対象にする（後ろに打ち残した助詞がありうるため）。
pub fn find_latin_spans(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let protected = protected_spans(text);
    latin_runs(&chars)
        .into_iter()
        .filter(|run| {
            let letters: String = chars[run.start..run.end].iter().collect();
            let has_lower = to_ascii_letters(&letters).chars().any(|ch| ch.is_ascii_lowercase());
            let glued = (run.start > 0 && is_japanese(chars[run.start - 1]))
                || (run.end < chars.len() && is_japanese(chars[run.end]));
            has_lower && glued && !overlaps_any(*run, &protected)
        })
        .collect()
}

fn slice(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

fn push_unique(splits: &mut Vec<Split>, split: Split) {
    if !splits.contains(&split) {
        splits.push(split);
    }
}

/// 英字の並び（半角）を、残す英単語と前後の打ち間違いの部分に分ける方法をすべて挙げる。Python の `split_latin_run`。
///
/// 大文字は Shift で打つのでローマ字にならない。残す部分は大文字をすべて含む。
/// 小文字だけの並びは、すべてローマ字か、先頭・末尾の `MIN_CORE_CHARS` 字以上を英単語として残す。
/// 英単語を残すとき、前後の打ち間違いの部分は `MAX_AFFIX_CHARS` 字まで。
pub fn split_latin_run(run: &str) -> Vec<Split> {
    let chars: Vec<char> = run.chars().collect();
    let length = chars.len();
    let uppers: Vec<usize> = (0..length).filter(|&i| chars[i].is_uppercase()).collect();
    // 英単語を残すときは、前後の打ち間違いの部分が MAX_AFFIX_CHARS 字以下のものだけを作る
    // （Python は全部作ってから捨てる。作る順は同じなので、結果は同じ）
    let shortest_core_end = length.saturating_sub(MAX_AFFIX_CHARS);
    let mut splits: Vec<Split> = Vec::new();
    if let (Some(&first), Some(&last)) = (uppers.first(), uppers.last()) {
        for i in 0..=first.min(MAX_AFFIX_CHARS) {
            for j in (last + 1).max(shortest_core_end)..=length {
                splits.push((slice(&chars, 0, i), slice(&chars, i, j), slice(&chars, j, length)));
            }
        }
    } else {
        splits.push((run.to_string(), String::new(), String::new()));
        for j in MIN_CORE_CHARS.max(shortest_core_end)..=length {
            splits.push((String::new(), slice(&chars, 0, j), slice(&chars, j, length)));
        }
        let last_prefix = length.saturating_sub(MIN_CORE_CHARS).min(MAX_AFFIX_CHARS);
        for i in 1..=last_prefix {
            splits.push((slice(&chars, 0, i), slice(&chars, i, length), String::new()));
        }
    }
    let mut unique = Vec::new();
    for split in splits {
        let short = split.0.chars().count() <= MAX_AFFIX_CHARS && split.2.chars().count() <= MAX_AFFIX_CHARS;
        if split.1.is_empty() || short {
            push_unique(&mut unique, split);
        }
    }
    unique
}

/// キー列を IME の規則で仮名にする。英字が残るときは `None`。
pub fn keys_to_kana(keys: &str) -> Option<String> {
    let kana = ime_convert(keys);
    (!kana.chars().any(|ch| ch.is_ascii_alphabetic())).then_some(kana)
}

/// `ROMAJI_WORD_MIN_CHARS` 字以上の小文字だけの並びで、打ったまま仮名になるか（sushi、kimono）。
pub fn is_romaji_word(run: &str) -> bool {
    let keys = to_ascii_letters(run);
    let lower = keys.chars().any(|ch| ch.is_lowercase()) && !keys.chars().any(|ch| ch.is_uppercase());
    keys.chars().count() >= ROMAJI_WORD_MIN_CHARS && lower && keys_to_kana(&keys).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stray_letter_between_kana_is_found() {
        assert_eq!(find_latin_spans("今日はさmくて眠い。"), vec![Span::new(4, 5)]);
        assert_eq!(
            find_latin_spans("資料はDrivenoフォルダにある。"),
            vec![Span::new(3, 10)]
        );
        assert!(find_latin_spans("明日のKPIは良い。").is_empty());
        assert!(find_latin_spans("これは pen です。").is_empty());
        assert!(find_latin_spans("`git`で入れる。").is_empty());
        assert_eq!(find_latin_spans("今日はさｍくて眠い。"), vec![Span::new(4, 5)]);
    }

    #[test]
    fn lowercase_runs_can_be_all_romaji_or_kept_whole() {
        let splits = split_latin_run("tmo");
        assert!(splits.contains(&("tmo".into(), String::new(), String::new())));
        assert!(splits.contains(&(String::new(), "tmo".into(), String::new())));
    }

    #[test]
    fn capitalised_words_keep_their_uppercase_letters() {
        let splits = split_latin_run("Drivede");
        assert!(splits.contains(&(String::new(), "Drive".into(), "de".into())));
        assert!(splits.iter().all(|(_, core, _)| core.contains('D')));
        let long = split_latin_run("Xylophonede");
        assert!(long
            .iter()
            .all(|(p, c, s)| c.is_empty() || (p.len() <= MAX_AFFIX_CHARS && s.len() <= MAX_AFFIX_CHARS)));
    }

    #[test]
    fn a_very_long_run_gives_only_short_affixes_quickly() {
        // 「a×1000 + X + a×1000」でも、分け方は前後 4 字までの組み合わせだけ（全部を作ってから捨てない）
        let run = format!("{}X{}", "a".repeat(1000), "a".repeat(1000));
        let started = std::time::Instant::now();
        let splits = split_latin_run(&run);
        assert!(started.elapsed().as_millis() < 200);
        // 前は 0〜4 字、後ろは 0〜4 字の 5×5 通りだけ（X を含む長い英単語を残す）
        assert_eq!(splits.len(), (MAX_AFFIX_CHARS + 1) * (MAX_AFFIX_CHARS + 1));
        let lower = "a".repeat(5000);
        let splits = split_latin_run(&lower);
        assert!(splits.len() <= 1 + 2 * (MAX_AFFIX_CHARS + 1));
        assert!(splits
            .iter()
            .all(|(p, c, s)| c.is_empty() || (p.len() <= MAX_AFFIX_CHARS && s.len() <= MAX_AFFIX_CHARS)));
    }

    #[test]
    fn long_lowercase_romaji_runs_are_words() {
        for (run, expected) in [
            ("sushi", true),
            ("kimono", true),
            ("ne", false),
            ("Slack", false),
            ("tmo", false),
            ("koro", true),
        ] {
            assert_eq!(is_romaji_word(run), expected, "{run}");
        }
    }

    #[test]
    fn keys_to_kana_rejects_leftover_letters() {
        assert_eq!(keys_to_kana("koro").as_deref(), Some("ころ"));
        assert_eq!(keys_to_kana("kro"), None);
        assert_eq!(keys_to_kana("ten").as_deref(), Some("てん"));
    }
}
