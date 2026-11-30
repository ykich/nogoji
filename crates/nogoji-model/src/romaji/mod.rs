//! romaji 段階: ローマ字入力の打ち間違い（日本語にくっついた英字）を、キー列の側で直す。
//! Python の参照実装 `eval/nogoji_eval/romaji_candidates.py` / `romaji_fix.py`（コミット b9f04f8。7d23e07 に片仮名の規則を足したもの）と同じ結果を出す。
//!
//! 流れ:
//! 1. 怪しい範囲: 小文字を含む英字の並びで、仮名・漢字に接しているもの（URL・コードの外）
//! 2. 窓: その英字と、左右に隣接する1語ずつ（Sudachi）。子音だけ先に確定して母音が抜けた形（kういう）は、右隣の語を窓に入れない
//! 3. 窓をキー列に戻す。仮名はそのまま、漢字・片仮名の隣の語は「残す」か「読みに戻す（費用あり）」の両方
//! 4. キー列に、打ち間違いの逆向きの編集（隣のキー・抜けたキー・重ね打ち・入れ替え）を1回加える
//! 5. IME の規則で仮名に戻し、英字が残る候補を捨てる
//! 6. 利用者の文字種を守る（元が仮名の部分は仮名のまま。読みに戻した漢字語の候補の上位だけ仮名漢字変換する）。
//!    英字だった部分は前後の文字種に合わせる（`scripts::latin_scripts`。片仮名に接していれば片仮名も作る）。
//!    片仮名の語を読みに戻した候補は、変換にかけず、その語ごと片仮名で書き直す
//! 7. 文を zenz の「左文脈」として採点し、編集の費用を引く。元の文より余裕 6 以上良いときだけ置き換える
//!
//! 決まりごと（Python と同じ）:
//! - 点数は、続きのトークンごとの対数確率の和で、長さで割らない
//! - 範囲ごとに独立に候補を選び、最後に重ならないものをまとめて当てる
//! - 小文字だけで 4 字以上、打ったまま仮名になる並び（sushi など）は触らない
//! - 同じ結果の文になる候補は、費用の安いほう、同じなら先に作ったほうを残す（`ordered::OrderedMap`）。
//!   作る順は、読み方（左隣の選択肢 → 右隣の選択肢 → 英字の分け方）→ 編集（距離 0、1）→ 文字種（平仮名が先）
//!
//! Python と違うところ:
//! - 候補は採点の上限の前にすべて作る（Python の説明文は「上限の前に全部作らない」）。Rust では候補作りが速く
//!   （候補 2504 個の重い窓でも1回 14ms）、途中で止めると同じ費用の候補の並びを Python とそろえにくいため
//! - 段階2 がない設定でも通す（`final_text` は romaji 段階の出力）
//! - 子音だけ先に確定して母音が抜けた形（kういう → こういう、mう少し → もう少し）の読み方を足す（`vowel_rest`）。
//!   右隣が母音で始まる平仮名の語で、英字の並び＋母音が1つの仮名になり、直前が数字・英字でないとき、右隣を窓に入れず、
//!   英字の直後に母音を1つ足す（費用 2）。
//!   Python は右隣を窓に入れる読み方しか作らず、k + う が「く」になって成り立たないので候補 0

pub mod change;
mod fixer;
pub mod kana;
pub mod keyboard;
pub(crate) mod ordered;
pub mod scripts;
pub mod select;
pub mod spans;
mod vowel_rest;
pub mod window;

/// romaji 段階の設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct RomajiSettings {
    /// 段階を通すか（既定は通す）。通さないときは、段階1 の出力をそのまま段階2 に渡す（従来の流れと同じ）
    pub enabled: bool,
}

impl Default for RomajiSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

pub use fixer::{
    check_text, round3, run_romaji, RomajiChoice, RomajiEdit, RomajiOutput, RomajiSpan, TopForm, BEAM_WIDTH,
    MAX_LATIN_SPANS, ROMAJI_THRESHOLD, SHORTLIST,
};
