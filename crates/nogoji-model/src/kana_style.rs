//! ひらがなにする処理（`kana_style`。**Python に対応する処理はない（Rust だけ）**）。ほかの段（段階1・ローマ字の段階・段階2・
//! 絞り込み・採点で戻す処理）がすべて終わった後の文に、最後に1回だけ通す。語と条件は `nogoji_core::kana_style_edits` の表。
//!
//! 採点で戻す処理より後に通すので、ここでの変更は戻されない。修正の強さ（段階1 の閾値）には関わらない。

use serde::Serialize;

use nogoji_core::{apply_kana_style, KanaEdit};

use crate::stage1::Analyzer;

/// ひらがなにする処理を通すか。既定は通す（アプリの設定「ひらがなで書くのがふつうの語を、ひらがなにする」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KanaStyleSettings {
    pub enabled: bool,
}

impl Default for KanaStyleSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// ひらがなにした箇所（位置は、この処理に渡した文の文字の番号）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KanaStyleOutput {
    pub edits: Vec<KanaEdit>,
    /// 文を解析できず（長すぎる文など）、何も変えずに飛ばしたか。校閲そのものは失敗にしない
    pub failed: bool,
}

/// `text` を解析して、ひらがなにした文と、その記録を返す。解析に失敗したら `text` のまま（`failed`）。
pub(crate) fn run_kana_style<A: Analyzer>(analyzer: &A, text: &str) -> (String, KanaStyleOutput) {
    let applied = analyzer
        .tokenize(text)
        .ok()
        .and_then(|morphemes| apply_kana_style(text, &morphemes).ok());
    match applied {
        Some((output, edits)) => (output, KanaStyleOutput { edits, failed: false }),
        None => (
            text.to_string(),
            KanaStyleOutput {
                edits: Vec::new(),
                failed: true,
            },
        ),
    }
}
