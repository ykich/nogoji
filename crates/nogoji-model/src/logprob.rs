//! logits（f32）から対数確率（f64）を求める計算。Python の `logits - np.logaddexp.reduce(logits)` と同じ式。
//!
//! 語彙の大きさの配列を毎回作らずに済むように、「正規化の項」と「1つのトークンの対数確率」を分けて求める。
//! どちらも、語彙全体の配列を作ってから要素を取り出すのと、同じ順番・同じ式で計算する（結果はビット単位で同じ）。

/// log(Σ exp(x))。最大値を引いてから足す（あふれを防ぐ）。
pub fn log_sum_exp(logits: &[f32]) -> f64 {
    let max = f64::from(logits.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let sum: f64 = logits.iter().map(|&x| (f64::from(x) - max).exp()).sum();
    max + sum.ln()
}

/// 語彙全体の対数確率。
pub fn log_softmax(logits: &[f32]) -> Vec<f64> {
    let log_sum = log_sum_exp(logits);
    logits.iter().map(|&x| f64::from(x) - log_sum).collect()
}

/// 1つのトークンの対数確率。`index` が語彙の外なら `None`。
pub fn token_logprob(logits: &[f32], index: usize) -> Option<f64> {
    let value = *logits.get(index)?;
    Some(f64::from(value) - log_sum_exp(logits))
}

/// 浮動小数の和（Python 3.12 以降の `sum()` と同じ、Neumaier の補正つきの足し方）。
///
/// 補正の項が有限で 0 でないときだけ足す（CPython と同じ。-inf を含む和が NaN にならないように）。
pub fn python_sum(values: &[f64]) -> f64 {
    let (mut sum, mut compensation) = (0.0f64, 0.0f64);
    for &x in values {
        let total = sum + x;
        compensation += if sum.abs() >= x.abs() {
            (sum - total) + x
        } else {
            (x - total) + sum
        };
        sum = total;
    }
    if compensation != 0.0 && compensation.is_finite() {
        sum + compensation
    } else {
        sum
    }
}

/// 対数確率の高い順に、上位 `width` 個の位置。同点は位置の小さいほう（全体を安定ソートしたときと同じ順）。
///
/// 全体は並べ替えず、上位 `width` 個を選んでから、その中だけを並べ替える。
pub fn top_indices(row: &[f64], width: usize) -> Vec<usize> {
    let by_rank = |a: &usize, b: &usize| row[*b].total_cmp(&row[*a]).then(a.cmp(b));
    let mut order: Vec<usize> = (0..row.len()).collect();
    if width == 0 {
        return Vec::new();
    }
    if width < order.len() {
        order.select_nth_unstable_by(width - 1, by_rank);
        order.truncate(width);
    }
    order.sort_by(by_rank);
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 試験用の決まった乱数（xorshift）。同点が出やすいように、値を少ない段階に丸める
    fn pseudo_random_logits(seed: u64, length: usize, levels: u64) -> Vec<f32> {
        let mut state = seed.max(1);
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % levels) as f32 * 0.25 - 10.0
            })
            .collect()
    }

    /// 元の実装（全体を安定ソートして先頭を取る）
    fn reference_top(row: &[f64], width: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..row.len()).collect();
        order.sort_by(|&a, &b| row[b].total_cmp(&row[a]));
        order.truncate(width);
        order
    }

    #[test]
    fn token_logprob_is_bitwise_equal_to_the_full_row() {
        for seed in 1..50 {
            let logits = pseudo_random_logits(seed, 300, 1000);
            let row = log_softmax(&logits);
            for index in [0, 7, 150, 299] {
                assert_eq!(
                    token_logprob(&logits, index).map(f64::to_bits),
                    Some(row[index].to_bits())
                );
            }
        }
        assert_eq!(token_logprob(&[0.0], 1), None);
    }

    #[test]
    fn python_sum_compensates_like_cpython() {
        // Python 3.12: sum([0.1] * 10) == 1.0、sum([1e16, 1.0, -1e16]) == 1.0
        assert_eq!(python_sum(&[0.1; 10]), 1.0);
        assert_eq!(python_sum(&[1e16, 1.0, -1e16]), 1.0);
        assert_eq!(python_sum(&[]), 0.0);
        assert_eq!(python_sum(&[-1.5, f64::NEG_INFINITY]), f64::NEG_INFINITY);
    }

    #[test]
    fn log_softmax_matches_a_known_value() {
        let row = log_softmax(&[0.0, 0.0]);
        assert!((row[0] - (0.5f64).ln()).abs() < 1e-15);
    }

    #[test]
    fn top_indices_matches_a_stable_full_sort_even_with_ties() {
        for seed in 1..200 {
            let row: Vec<f64> = pseudo_random_logits(seed, 257, 6).into_iter().map(f64::from).collect();
            for width in [1, 4, 10, 256, 257, 300] {
                assert_eq!(
                    top_indices(&row, width),
                    reference_top(&row, width),
                    "seed {seed} width {width}"
                );
            }
        }
        assert!(top_indices(&[1.0, 2.0], 0).is_empty());
    }
}
