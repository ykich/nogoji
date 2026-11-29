//! 1字ずつに割れた漢字を直す処理の結果と数。

use serde::Serialize;

use crate::stage1::Stage1Edit;

/// 数（記録用。文は含まない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct SplitKanjiStats {
    /// 通せなかった（段階2 の採点がない・読みの索引がない）なら 1
    pub unavailable: usize,
    /// 確かめた並び
    pub spans: usize,
    /// 上限（`super::MAX_SPLIT_KANJI_SPANS`）を超えて確かめなかった並び
    pub skipped_spans: usize,
    /// 読みの候補が1つもなかった並び
    pub spans_without_readings: usize,
    /// 上限（`super::MAX_SPLIT_KANJI_READINGS`）を超えて変換しなかった読み（並びの分の合計）
    pub capped_readings: usize,
    /// 読みを探す並びの数が上限（`readings::MAX_READING_SEARCH_STEPS`）に達した並び
    pub reading_search_capped: usize,
    /// 1回の校閲で試した、読みの選び方の数の合計（上限は `super::MAX_RUN_READING_SEARCH_STEPS`）
    pub reading_search_steps: usize,
    /// 1回の校閲の合計の上限に達して、読みを探さなかった・途中でやめた並び（`reading_search_capped` とは別に数える）
    pub reading_budget_exhausted: usize,
    /// 行の元の点数を測れず、変換しなかった並び（`unscorable_lines` と `failed_scores` の行の並びと、採点をやめた後の並び）
    pub unjudged_spans: usize,
    /// 元の点数が測れなかった行（長すぎる・空）
    pub unscorable_lines: usize,
    /// zenz の貪欲法を呼んだ回数（同じ並びの同じ読みは1回だけ）
    pub conversions: usize,
    /// プロンプトを作れなかった読み（読みが空。索引の読みは空にならないので、ふつうは 0）
    pub prompt_failures: usize,
    /// プロンプトが長すぎて変換できなかった読み
    pub conversion_overflows: usize,
    /// 採点した候補
    pub candidates: usize,
    /// 候補を当てた行が測れなかった（長すぎる・空）
    pub unscorable_candidates: usize,
    /// 採点の想定外の失敗（llama.cpp の評価の失敗・有限でない点数）。元の行でも候補の行でも数える
    pub failed_scores: usize,
    /// 採点を呼んだ回数
    pub score_calls: usize,
    /// 想定外の採点の失敗が `super::MAX_CONSECUTIVE_SCORE_FAILURES` 回続き、その回の残りの採点をやめたなら 1
    /// （やめた後の並びは `unjudged_spans` に数える）
    pub scoring_stopped: usize,
    /// 置き換えた並び
    pub replaced: usize,
}

/// この処理の結果。
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SplitKanjiOutput {
    /// 置き換え（位置の順。位置は段階1 の入力の文字の番号。`margin` は上げ幅（小数点以下4桁））
    pub edits: Vec<Stage1Edit>,
    pub stats: SplitKanjiStats,
}

impl SplitKanjiOutput {
    /// 通せなかった（段階2 の採点がない・読みの索引がない）ときの結果。
    pub fn unavailable() -> Self {
        Self {
            edits: Vec::new(),
            stats: SplitKanjiStats {
                unavailable: 1,
                ..SplitKanjiStats::default()
            },
        }
    }
}
