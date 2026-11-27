//! コマンドの形の道具の名前を、正しい表記でなく打ったまま（小文字）にする（Python の
//! `romaji_full_segment.typed_names_in_command_form`。ユーザー決定 Q5 = A、2026-11-25）。
//!
//! コマンドの形: 表の「ツール」の節の名前（git・docker・go）が語全体で、後ろに空白1つがあり、次の語全体が1つの英単語の
//! 単位で、コマンドの語か読めない英単語（`is_command_word`）。git rebase main → git rebase main、docker run → docker run。
//! 道具でない名前（excel file → Excel file）、次が読める英単語・ローマ字の語でもある綴り・語の一部・ローマ字・並びの
//! 終わりなら、今までどおり正しい表記。2語以上の名前の語（`Piece::name`）は小文字にしない。

use super::kana::is_readable;
use super::names::{is_word_end, is_word_start};
use super::phrase::is_romaji_homograph;
use super::sections::{bundled_sections, ROMAJI_READABLE_KEYS};
use super::segment::Piece;
use super::table::EnglishTable;

/// 並びの中の語の区切り
const WORD_SEPARATOR: char = ' ';

/// 並びがコマンドの行の頭か（Python の `looks_like_command_line`。2026-11-26）: 最初の語が表の「ツール」の節の名前で、
/// ほかの語がすべてコマンドの語（`is_command_word`）。cargo build、pip install、uv run pytest、cargo は真。
/// mazu pip install、cargo build shite、go demo は偽。呼ぶ側（fixer）は、並びの直後にオプション（-r・--release）が
/// あるときだけ使い、並びを英語として残す（打ったまま）。
pub fn looks_like_command_line(run: &str, table: &EnglishTable) -> bool {
    let mut words = run.split(WORD_SEPARATOR);
    let tool = words.next().unwrap_or_default();
    if !bundled_sections().tool_names.contains(tool) {
        return false;
    }
    words.all(|word| !word.is_empty() && is_command_word(word, table))
}

/// 区切りを決める前の道 `path` の、コマンドの形の道具の名前を打ったままにした道。候補は足さずに置き換える。
pub fn typed_names_in_command_form(run: &[char], table: &EnglishTable, path: &[Piece]) -> Vec<Piece> {
    let mut pieces = path.to_vec();
    for index in 0..path.len().saturating_sub(2) {
        let piece = &path[index];
        let after = &path[index + 2];
        let typed: String = run[piece.start..piece.end].iter().collect();
        let tool = piece.english && !piece.name && bundled_sections().tool_names.contains(&typed);
        let respelled = table.get(&typed).is_some_and(|spelling| spelling != typed);
        let separated = is_word_start(run, piece.start) && path[index + 1].mark;
        if tool && respelled && separated && after.english && is_word_end(run, after.end) {
            let next: String = run[after.start..after.end].iter().collect();
            if is_command_word(&next, table) {
                pieces[index] = Piece::new(piece.start, piece.end, typed, true);
            }
        }
    }
    pieces
}

/// コマンドの形の次の語か: 表のコマンドの語、表で表記が打ち方と同じでローマ字として読めない語（`ROMAJI_READABLE_KEYS`
/// でない）、表になくローマ字として読めない英字の語（`ROMAJI_HOMOGRAPHS` でない）。
fn is_command_word(word: &str, table: &EnglishTable) -> bool {
    if bundled_sections().command_words.contains(word) {
        return true;
    }
    if let Some(spelling) = table.get(word) {
        return spelling == word && !ROMAJI_READABLE_KEYS.contains(&word);
    }
    let chars: Vec<char> = word.chars().collect();
    !chars.is_empty()
        && chars.iter().all(char::is_ascii_alphabetic)
        && !is_romaji_homograph(word)
        && !is_readable(&chars)
}
