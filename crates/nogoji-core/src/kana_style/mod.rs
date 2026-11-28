//! ひらがなで書くのがふつうの語を、ひらがなにする（例: 殆ど → ほとんど、書いて下さい → 書いてください）。
//!
//! Python の試作に対応する処理はない（Rust だけ）。語と条件は表（`table`）にある。形態素（Sudachi の分割単位 C）の
//! 品詞・読み・前後の語で使い分けを見分け、表に合う語だけを置き換える。守る範囲（コード・URL）の中は触らない。

mod table;

use serde::Serialize;

use crate::protected::protected_spans;
use crate::reading::Morpheme;
use crate::text::{apply_edits, overlaps_any, Edit, EditError, Span};
use table::{After, Before, Entry, Form, ENTRIES};

/// ひらがなにした1か所。位置は入力の文の文字（Unicode スカラー値）の番号で、形態素1つ分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KanaEdit {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
}

const POS_PARTICLE: &str = "助詞";
const POS_CONJUNCTIVE_PARTICLE: &str = "接続助詞";
const POS_AUXILIARY_VERB: &str = "助動詞";
const POS_ADJECTIVE: &str = "形容詞";
const POS_NON_INDEPENDENT: &str = "非自立可能";
const POS_SYMBOL: &str = "補助記号";
const POS_SPACE: &str = "空白";
const TE_DE: &[&str] = &["て", "で"];
/// 文の頭とみなす記号（`補助記号` の中分類）
const SENTENCE_OPENERS: &[&str] = &["句点", "括弧開"];
/// 「従って」の後に来たら動詞（従ってください・従っている）とみなす品詞
const AFTER_VERB_TE: &[&str] = &["動詞", "形容詞", "助動詞", "助詞"];
/// 打ち消しの助動詞の活用の型（ない・なかっ・ず・ぬ・ません の ん）
const NEGATIVE_AUXILIARIES: &[&str] = &["助動詞-ナイ", "助動詞-ヌ"];
/// 打ち消しの形容詞「ない」（好きではない・寒くない）の書き出し
const NEGATIVE_ADJECTIVE_HEADS: &[&str] = &["な", "無"];

/// `text` を `morphemes`（`text` を解析したもの）で見て、ひらがなにする箇所を返す（位置の順）。
///
/// 形態素の位置が `text` と合わないもの（表層が食い違う）と、守る範囲に重なるものは飛ばす。
pub fn kana_style_edits(text: &str, morphemes: &[Morpheme]) -> Vec<KanaEdit> {
    let chars: Vec<char> = text.chars().collect();
    let protected = protected_spans(text);
    morphemes
        .iter()
        .enumerate()
        .filter(|(_, morpheme)| matches_text(&chars, morpheme))
        .filter(|(_, morpheme)| !overlaps_any(Span::new(morpheme.start, morpheme.end), &protected))
        .filter_map(|(index, morpheme)| {
            let after = ENTRIES.iter().find_map(|entry| rewrite(entry, morphemes, index))?;
            Some(KanaEdit {
                start: morpheme.start,
                end: morpheme.end,
                before: morpheme.surface.clone(),
                after,
            })
        })
        .collect()
}

/// `kana_style_edits` を当てはめた文と、その箇所。
pub fn apply_kana_style(text: &str, morphemes: &[Morpheme]) -> Result<(String, Vec<KanaEdit>), EditError> {
    let edits = kana_style_edits(text, morphemes);
    let replacements: Vec<Edit> = edits
        .iter()
        .map(|edit| Edit::new(edit.start, edit.end, edit.after.clone()))
        .collect();
    Ok((apply_edits(text, &replacements)?, edits))
}

fn matches_text(chars: &[char], morpheme: &Morpheme) -> bool {
    morpheme.start <= morpheme.end
        && morpheme.end <= chars.len()
        && chars[morpheme.start..morpheme.end]
            .iter()
            .copied()
            .eq(morpheme.surface.chars())
}

/// 表の1行 `entry` が `morphemes[index]` に合えば、ひらがなにした形。
fn rewrite(entry: &Entry, morphemes: &[Morpheme], index: usize) -> Option<String> {
    let morpheme = &morphemes[index];
    let kana = kana_form(entry.form, &morpheme.surface)?;
    let fits = one_of(entry.pos, pos_at(morpheme, 0))
        && one_of(entry.conjugation, pos_at(morpheme, 4))
        && morpheme.reading.starts_with(entry.reading)
        && before_fits(entry.before, morphemes, index)
        && after_fits(
            entry.after,
            morphemes,
            index,
            is_bare_stem(entry.form, &morpheme.surface),
        );
    fits.then_some(kana)
}

/// 表記が語幹だけ（活用語尾がない）か。
fn is_bare_stem(form: Form, surface: &str) -> bool {
    matches!(form, Form::Stem { stem, .. } if stem == surface)
}

/// 表記が形に合えば、ひらがなにした表記。
fn kana_form(form: Form, surface: &str) -> Option<String> {
    match form {
        Form::Word { surfaces, kana } => surfaces.contains(&surface).then(|| kana.to_string()),
        Form::Stem { stem, kana } => {
            let rest = surface.strip_prefix(stem)?;
            rest.chars().all(is_hiragana).then(|| format!("{kana}{rest}"))
        }
    }
}

fn is_hiragana(ch: char) -> bool {
    ('\u{3041}'..='\u{309F}').contains(&ch)
}

fn pos_at(morpheme: &Morpheme, level: usize) -> &str {
    morpheme.pos.get(level).map_or("", String::as_str)
}

/// `allowed` が空ならどれでもよい。
fn one_of(allowed: &[&str], value: &str) -> bool {
    allowed.is_empty() || allowed.contains(&value)
}

fn is_te_de(morpheme: &Morpheme) -> bool {
    pos_at(morpheme, 0) == POS_PARTICLE
        && pos_at(morpheme, 1) == POS_CONJUNCTIVE_PARTICLE
        && TE_DE.contains(&morpheme.surface.as_str())
}

fn before_fits(before: Before, morphemes: &[Morpheme], index: usize) -> bool {
    let previous = index.checked_sub(1).map(|i| &morphemes[i]);
    match before {
        Before::Anywhere => true,
        Before::TeDe => previous.is_some_and(is_te_de),
        Before::SentenceStartConjunction => {
            // 改行・空白は飛ばして、その前の語で決める（「手順に\n従って」は動詞）
            let previous = morphemes[..index]
                .iter()
                .rev()
                .find(|morpheme| pos_at(morpheme, 0) != POS_SPACE);
            // 「て」の後も、改行・空白を飛ばして見る（「従って\nください」は動詞）
            let after_te = morphemes[(index + 2).min(morphemes.len())..]
                .iter()
                .find(|morpheme| pos_at(morpheme, 0) != POS_SPACE);
            previous.map_or(true, starts_sentence)
                && morphemes.get(index + 1).is_some_and(is_te_de)
                && after_te.map_or(true, |next| !AFTER_VERB_TE.contains(&pos_at(next, 0)))
        }
    }
}

/// この語（空白でない）の後は文の頭か（句点・開き括弧）。
fn starts_sentence(morpheme: &Morpheme) -> bool {
    pos_at(morpheme, 0) == POS_SYMBOL && SENTENCE_OPENERS.contains(&pos_at(morpheme, 1))
}

fn after_fits(after: After, morphemes: &[Morpheme], index: usize, bare_stem: bool) -> bool {
    let next = morphemes.get(index + 1);
    match after {
        After::Anything => true,
        After::Surface(surfaces) => next.is_some_and(|next| surfaces.contains(&next.surface.as_str())),
        After::NotSurface(surfaces) => !next.is_some_and(|next| surfaces.contains(&next.surface.as_str())),
        After::NotBefore {
            conjugation,
            pos_after_bare_stem,
        } => !next.is_some_and(|next| {
            conjugation.contains(&pos_at(next, 4)) || (bare_stem && pos_after_bare_stem.contains(&pos_at(next, 0)))
        }),
        After::NegationInClause => negation_in_clause(&morphemes[index + 1..]),
    }
}

/// 節の終わり（読点・句点・改行など・「て」「で」のほかの接続助詞）までに打ち消しがあるか。
fn negation_in_clause(rest: &[Morpheme]) -> bool {
    for morpheme in rest {
        if is_negation(morpheme) {
            return true;
        }
        if ends_clause(morpheme) {
            return false;
        }
    }
    false
}

fn is_negation(morpheme: &Morpheme) -> bool {
    match pos_at(morpheme, 0) {
        POS_AUXILIARY_VERB => NEGATIVE_AUXILIARIES.contains(&pos_at(morpheme, 4)),
        POS_ADJECTIVE => {
            pos_at(morpheme, 1) == POS_NON_INDEPENDENT
                && NEGATIVE_ADJECTIVE_HEADS
                    .iter()
                    .any(|head| morpheme.surface.starts_with(head))
        }
        _ => false,
    }
}

fn ends_clause(morpheme: &Morpheme) -> bool {
    match pos_at(morpheme, 0) {
        POS_SYMBOL | POS_SPACE => true,
        POS_PARTICLE => pos_at(morpheme, 1) == POS_CONJUNCTIVE_PARTICLE && !is_te_de(morpheme),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
