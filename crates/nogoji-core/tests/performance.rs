//! 速さの回帰を防ぐテスト（保護範囲がたくさんある長い入力）。例文はこのテスト用に作ったもの。

use std::time::{Duration, Instant};

use nogoji_core::{split_pieces, SplitMode};

/// インラインコードが 20000 個ある入力（約 8 万文字）。保護範囲の判定が「文字数 × 範囲の数」だと数秒かかる
const REPEATS: usize = 20_000;
/// 判定が二分探索なら、debug ビルドでも数十ミリ秒で終わる。遅い CI でも落ちないよう、余裕をもたせた上限
const TIME_LIMIT: Duration = Duration::from_millis(500);

#[test]
fn many_protected_spans_are_split_quickly() {
    let text = "`a` ".repeat(REPEATS) + "あ。";
    for mode in [SplitMode::None, SplitMode::Lines, SplitMode::Sentences] {
        let started = Instant::now();
        let pieces = split_pieces(&text, mode);
        let elapsed = started.elapsed();
        assert!(
            pieces.iter().any(|piece| piece.send),
            "{mode:?}: 保護範囲の外の「あ」は送る"
        );
        println!("{mode:?}: {elapsed:?}");
        assert!(elapsed < TIME_LIMIT, "{mode:?} が遅い: {elapsed:?}");
    }
}
