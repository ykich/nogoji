//! 段階2（汎用 LLM）の出力から、打ち間違いの修正として受け入れてよい変更だけを残す。
//! Python の `stage2_filter` と `pipeline.final_output` と同じ結果を出す。
//!
//! 段階2 の入力と出力の違いを1か所ずつ見て、次の変更は元に戻す。
//!
//! - `protected`: コードや URL の中の変更
//! - `kanji`: 両側に漢字がある変更（漢字語を別の漢字語にする変更）
//! - `too_large`: 1か所の文字数が上限を超える変更
//!
//! strict（`Strictness::Strict`）のときだけ、次も元に戻す。
//!
//! - `same_reading`: 漢字が絡み、文の読みが変わらない変更
//! - `symbol`: 記号や句読点だけの変更
//! - `reading_error`: 読みを求められなかったので、確かめられなかった変更
//!
//! 本番の設定（Python の `q_infer.py --filtered-out`）は、上限 2 文字・strict なし。`FilterOptions::default()` がそれ。

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::edits::{
    changes_chars, is_wrapped, restore_outer_whitespace, revert_whitespace_edits, WRAPPED_MIN_EXTRA_CHARS,
};
use crate::protected::protected_spans_chars;
use crate::pytext::{is_symbol, strip, to_chars, to_string};
use crate::reading::Reading;
use crate::text::{apply_edits_chars, has_kanji, has_kanji_chars, Edit, EditError, Span, SpanSet};

/// 1か所の変更で許す文字数（置き換えは長いほう）の既定値。
pub const DEFAULT_MAX_EDIT_CHARS: usize = 2;
const MIN_MAX_EDIT_CHARS: usize = 1;

/// 変更を元に戻した理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevertReason {
    Protected,
    Kanji,
    TooLarge,
    SameReading,
    Symbol,
    ReadingError,
    /// romaji 段階（nogoji-model）が直した所、またはそれに接する所を、段階2 が書き換えた。
    /// この crate の絞り込み（`filter_edits` / `final_output`）は使わない。nogoji-model が後から戻すときの理由
    RomajiFixed,
    /// 段階2 が、漢字の隣から漢字を消しただけの変更（nogoji-model の `kanji_deletion`）。Python に対応するものはない。
    /// この crate の絞り込み（`filter_edits` / `final_output`）は使わない。nogoji-model が後から戻すときの理由
    KanjiDeleted,
    /// 段階2 が、漢字のない所に漢字を足した変更（nogoji-model の `kanji_addition`）。仮名を漢字にする置き換えと、
    /// 漢字を含む挿入。同じ行でその漢字を消した変更（漢字の移動のもう半分）も、この理由で戻す。Python に対応するものはない。
    /// この crate の絞り込み（`filter_edits` / `final_output`）は使わない。nogoji-model が後から戻すときの理由
    KanjiAdded,
    /// 段階2 の変更が、段階2 のモデルで採点した行の対数確率をほとんど上げなかった（nogoji-model の `score_gate`）。
    /// Python に対応するものはない。この crate の絞り込み（`filter_edits` / `final_output`）は使わない。
    /// nogoji-model が後から戻すときの理由
    LowScoreGain,
    /// 段階2 の1つの書き換えを差分が2か所に割り、片方が字数の上限（`TooLarge`）か漢字を足す変更（`KanjiAdded`）で
    /// 戻ったときに、同じ行ですぐ隣（間が1字以内）に残っていた仮名だけの変更（nogoji-model の `orphan_half`）。
    /// Python に対応するものはない。この crate の絞り込み（`filter_edits` / `final_output`）は使わない。
    /// nogoji-model が後から戻すときの理由
    PartnerReverted,
    /// 段階2 の変更が、意図どおりの直し（nogoji-model の `intent_fix`）が当てた直しと重なった（直しを優先する）。
    /// Python に対応するものはない。この crate の絞り込み（`filter_edits` / `final_output`）は使わない。
    /// nogoji-model が後から戻すときの理由
    ReplacedByIntentFix,
}

impl RevertReason {
    /// Python と同じ名前。
    pub fn as_str(self) -> &'static str {
        match self {
            RevertReason::Protected => "protected",
            RevertReason::Kanji => "kanji",
            RevertReason::TooLarge => "too_large",
            RevertReason::SameReading => "same_reading",
            RevertReason::Symbol => "symbol",
            RevertReason::ReadingError => "reading_error",
            RevertReason::RomajiFixed => "romaji_fixed",
            RevertReason::KanjiDeleted => "kanji_deleted",
            RevertReason::KanjiAdded => "kanji_added",
            RevertReason::LowScoreGain => "low_score_gain",
            RevertReason::PartnerReverted => "partner_reverted",
            RevertReason::ReplacedByIntentFix => "replaced_by_intent_fix",
        }
    }
}

/// 絞り込みの厳しさ。
#[derive(Clone, Copy)]
pub enum Strictness<'a> {
    /// 本番の設定。`protected` / `kanji` / `too_large` だけを戻す
    Standard,
    /// 追加の検証用。読みを求める関数を使って `same_reading` / `symbol` / `reading_error` も戻す
    Strict(&'a dyn Reading),
}

#[derive(Clone, Copy)]
pub struct FilterOptions<'a> {
    /// 1か所の変更で許す文字数（1 以上）
    pub max_edit_chars: usize,
    pub strictness: Strictness<'a>,
}

impl Default for FilterOptions<'_> {
    fn default() -> Self {
        Self {
            max_edit_chars: DEFAULT_MAX_EDIT_CHARS,
            strictness: Strictness::Standard,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FilterError {
    #[error("max_edit_chars は 1 以上: {0}")]
    InvalidMaxEditChars(usize),
    #[error(transparent)]
    Edit(#[from] EditError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertedEdit {
    pub edit: Edit,
    pub reason: RevertReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterResult {
    /// 残した変更だけを当てはめた文
    pub text: String,
    pub kept: Vec<Edit>,
    pub reverted: Vec<RevertedEdit>,
}

fn normalize_chars(text: &[char], output: &[char]) -> Vec<char> {
    if strip(output).is_empty() {
        return Vec::new();
    }
    revert_whitespace_edits(text, &restore_outer_whitespace(text, output))
}

/// LLM の出力を後始末する（前後の空白を元の文に合わせて戻す・空白だけの変更を戻す）。
/// 空（空白だけ）の出力は、空のまま返す（「変更なし」に読み替えない）。
pub fn normalize_output(text: &str, output: &str) -> String {
    to_string(&normalize_chars(&to_chars(text), &to_chars(output)))
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// 変更1か所の文字数。置き換えは、長いほうの文字数で数える。
fn edit_size(edit: &Edit) -> usize {
    (edit.end - edit.start).max(char_count(&edit.replacement))
}

/// 文の先頭か末尾に触れる変更が、文を何文字のばしたか。端に触れない変更と、短くする変更は 0。
fn edge_growth(text_length: usize, edit: &Edit) -> usize {
    if edit.start != 0 && edit.end != text_length {
        return 0;
    }
    char_count(&edit.replacement).saturating_sub(edit.end - edit.start)
}

fn is_wrapped_chars(text: &[char], output: &[char], max_edit_chars: usize) -> bool {
    if is_wrapped(text, output) {
        return true;
    }
    let growths: Vec<usize> = changes_chars(text, output)
        .iter()
        .map(|edit| edge_growth(text.len(), edit))
        .collect();
    growths.iter().sum::<usize>() >= WRAPPED_MIN_EXTRA_CHARS || growths.iter().any(|&growth| growth > max_edit_chars)
}

/// 出力に、前置き・後書き・コードブロックが付け足されているか。`output` は `normalize_output` を通したもの。
///
/// 次のどれかに当てはまれば、付け足しありとする。
/// - 元の文がコードブロックで始まらないのに出力がコードブロックで始まる、または、
///   出力が元の文を丸ごと含み前後に合わせて 8 文字以上が足されている
/// - 文の先頭と末尾でのびた文字数が、合わせて 8 文字以上
/// - 先頭か末尾の1か所で、`max_edit_chars` を超えてのびている
pub fn is_wrapped_output(text: &str, output: &str, max_edit_chars: usize) -> bool {
    is_wrapped_chars(&to_chars(text), &to_chars(output), max_edit_chars)
}

/// 変更の範囲が、触ってはいけない範囲にかかっているか。
/// 挿入（長さ 0）は、範囲の内側だけでなく、範囲の両端に接するものも含める。
fn in_protected(edit: &Edit, protected: &SpanSet) -> bool {
    if edit.start == edit.end {
        return protected.touches(edit.start);
    }
    protected.overlaps(Span::new(edit.start, edit.end))
}

fn is_symbol_only(chars: &[char]) -> bool {
    !chars.is_empty() && chars.iter().all(|&ch| is_symbol(ch))
}

fn touches_kanji(text: &[char], edit: &Edit) -> bool {
    has_kanji_chars(&text[edit.start..edit.end]) || has_kanji(&edit.replacement)
}

/// edits を当てても文の読みが変わらなければ `SameReading`。読みを求められなければ `ReadingError`。
fn same_reading_reason(text: &[char], edits: &[Edit], reading: &dyn Reading) -> Option<RevertReason> {
    let Ok(edited) = apply_edits_chars(text, edits) else {
        return Some(RevertReason::ReadingError);
    };
    // 尋ねる順番も Python と同じ（変更後の文 → 元の文）。先に失敗したら、もう一方は尋ねない
    let Ok(after) = reading.reading(&edited) else {
        return Some(RevertReason::ReadingError);
    };
    match reading.reading(&to_string(text)) {
        Ok(before) => (after == before).then_some(RevertReason::SameReading),
        Err(_) => Some(RevertReason::ReadingError),
    }
}

fn strict_reason(text: &[char], edit: &Edit, reading: &dyn Reading) -> Option<RevertReason> {
    let replacement = to_chars(&edit.replacement);
    let sides = [&text[edit.start..edit.end], replacement.as_slice()];
    if sides
        .iter()
        .filter(|side| !side.is_empty())
        .all(|side| is_symbol_only(side))
    {
        return Some(RevertReason::Symbol);
    }
    if touches_kanji(text, edit) {
        return same_reading_reason(text, std::slice::from_ref(edit), reading);
    }
    None
}

/// 変更1か所を元に戻す理由。受け入れるなら `None`。
fn revert_reason(text: &[char], edit: &Edit, protected: &SpanSet, options: &FilterOptions) -> Option<RevertReason> {
    if in_protected(edit, protected) {
        return Some(RevertReason::Protected);
    }
    if has_kanji_chars(&text[edit.start..edit.end]) && has_kanji(&edit.replacement) {
        return Some(RevertReason::Kanji);
    }
    if edit_size(edit) > options.max_edit_chars {
        return Some(RevertReason::TooLarge);
    }
    match options.strictness {
        Strictness::Standard => None,
        Strictness::Strict(reading) => strict_reason(text, edit, reading),
    }
}

/// 1つずつなら読みが変わる変更でも、同時に当てると読みが元のままになることがある。
/// 残した変更をすべて当てた文の読みが元と同じなら、漢字が絡む変更をまとめて戻す。
fn revert_jointly_same_reading(
    text: &[char],
    kept: Vec<Edit>,
    reading: &dyn Reading,
) -> (Vec<Edit>, Vec<RevertedEdit>) {
    if !kept.iter().any(|edit| touches_kanji(text, edit)) {
        return (kept, Vec::new());
    }
    let Some(reason) = same_reading_reason(text, &kept, reading) else {
        return (kept, Vec::new());
    };
    let (with_kanji, without): (Vec<Edit>, Vec<Edit>) = kept.into_iter().partition(|edit| touches_kanji(text, edit));
    (
        without,
        with_kanji
            .into_iter()
            .map(|edit| RevertedEdit { edit, reason })
            .collect(),
    )
}

fn filter_chars(text: &[char], output: &[char], options: &FilterOptions) -> Result<FilterResult, FilterError> {
    if options.max_edit_chars < MIN_MAX_EDIT_CHARS {
        return Err(FilterError::InvalidMaxEditChars(options.max_edit_chars));
    }
    let protected = SpanSet::new(&protected_spans_chars(text));
    let mut kept = Vec::new();
    let mut reverted = Vec::new();
    for edit in changes_chars(text, output) {
        match revert_reason(text, &edit, &protected, options) {
            None => kept.push(edit),
            Some(reason) => reverted.push(RevertedEdit { edit, reason }),
        }
    }
    if let Strictness::Strict(reading) = options.strictness {
        let (still_kept, jointly_reverted) = revert_jointly_same_reading(text, kept, reading);
        kept = still_kept;
        reverted.extend(jointly_reverted);
        reverted.sort_by(|a, b| (&a.edit, a.reason.as_str()).cmp(&(&b.edit, b.reason.as_str())));
    }
    Ok(FilterResult {
        text: apply_edits_chars(text, &kept)?,
        kept,
        reverted,
    })
}

/// `text` を `output` にする変更を1か所ずつ見て、受け入れてよいものだけを `text` に当てはめる。
///
/// `output` は `normalize_output` を通したものを渡す。`max_edit_chars` が 0 なら `FilterError`。
pub fn filter_edits(text: &str, output: &str, options: &FilterOptions) -> Result<FilterResult, FilterError> {
    filter_chars(&to_chars(text), &to_chars(output), options)
}

/// 段階2 の出力がどう扱われたか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage2Status {
    /// 変更を選り分けた。`text` は、残した変更だけを当てはめた文
    Filtered,
    /// LLM の出力が空だった。`text` は空。アプリでは段階2 の失敗として、段階1 の出力に戻す
    Empty,
    /// 前置きやコードブロックの付け足しがあった。`text` は付け足しごとの出力。アプリでは段階1 の出力に戻す
    Wrapped,
}

/// 変更1か所を、元の文の該当部分（`before`）つきで表したもの。位置の単位は文字（Unicode スカラー値）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptEdit {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertedChange {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub reason: RevertReason,
}

/// `final_output` の結果。Python の `pipeline.final_output` の戻り値と同じ中身。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stage2Outcome {
    pub status: Stage2Status,
    /// Python の `final_output` が返す文（`status` が `Filtered` でないときは、選り分けていない出力）
    pub text: String,
    pub kept: Vec<KeptEdit>,
    pub reverted: Vec<RevertedChange>,
}

impl Stage2Outcome {
    pub fn is_wrapped(&self) -> bool {
        self.status == Stage2Status::Wrapped
    }

    /// 採用してよい文。段階2 が失敗（空・付け足しあり）なら `None`（呼び出し側は段階1 の出力を使う）。
    pub fn accepted_text(&self) -> Option<&str> {
        (self.status == Stage2Status::Filtered).then_some(self.text.as_str())
    }
}

fn unfiltered(status: Stage2Status, text: &[char]) -> Stage2Outcome {
    Stage2Outcome {
        status,
        text: to_string(text),
        kept: Vec::new(),
        reverted: Vec::new(),
    }
}

/// 段階2 の入力 `text` と LLM の出力から、最終的な文と、残した変更・元に戻した変更を返す。
///
/// 手順は `normalize_output` → `is_wrapped_output` → `filter_edits`。
/// 空の出力と、付け足しのある出力は、選り分けずにそのまま返す（壊れた出力を「変更なし」に見せないため）。
pub fn final_output(text: &str, llm_output: &str, options: &FilterOptions) -> Result<Stage2Outcome, FilterError> {
    let chars = to_chars(text);
    let normalized = normalize_chars(&chars, &to_chars(llm_output));
    if normalized.is_empty() {
        return Ok(unfiltered(Stage2Status::Empty, &normalized));
    }
    if is_wrapped_chars(&chars, &normalized, options.max_edit_chars) {
        return Ok(unfiltered(Stage2Status::Wrapped, &normalized));
    }
    let result = filter_chars(&chars, &normalized, options)?;
    let before = |edit: &Edit| to_string(&chars[edit.start..edit.end]);
    let kept = result
        .kept
        .iter()
        .map(|edit| KeptEdit {
            start: edit.start,
            end: edit.end,
            before: before(edit),
            after: edit.replacement.clone(),
        })
        .collect();
    let reverted = result
        .reverted
        .iter()
        .map(|RevertedEdit { edit, reason }| RevertedChange {
            start: edit.start,
            end: edit.end,
            before: before(edit),
            after: edit.replacement.clone(),
            reason: *reason,
        })
        .collect();
    Ok(Stage2Outcome {
        status: Stage2Status::Filtered,
        text: result.text,
        kept,
        reverted,
    })
}
