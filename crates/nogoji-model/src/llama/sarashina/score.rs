//! 全文ローマ字の段階の判定役の採点（Python の `romaji_full_judge.SarashinaScorer` と同じ入力と計算）。
//!
//! - 入力: BOS + 行のトークン（BOS なし・特殊トークンを解釈しない）+ EOS。全部で `SCORE_CONTEXT` トークンまで。
//!   バイト数が `MAX_SCORE_LINE_BYTES` を超える行は、トークンにせずに「長すぎる」にする（Python でも長すぎる行）
//! - 行の点数 = 行のトークンの対数確率の合計（EOS は含めない。EOS の対数確率は `end_log_prob`）
//! - 生成のコンテキストとは別の小さなコンテキストで、毎回 KV キャッシュを空にしてから読む（段階2 の生成に触らない）
//! - flash attention は使わない（Python の llama-cpp-python の既定。使うと対数確率が 1e-2 程度ずれる）
//! - 全位置の logits を求める。メモリを抑えるため `SCORE_BATCH` トークンずつ評価する
//!   （それより短い行は Python と同じ1回の評価になる）
//! - 短い行は、EOS の後ろに印を足して `MIN_SCORE_TOKENS` トークンにしてから評価する。後ろに足した印は、因果的な
//!   注意なので前の位置の logits を変えない。この版の llama.cpp（ggml 0.26）は 16 トークン以下のバッチで別の計算の
//!   道筋を通り、行によって対数確率が Python と 4〜5 ずれた（dev の 3 行。17 トークン以上なら Python と 1e-3 未満）

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;

use super::super::{context_params, ContextShape, FlashAttention, QModelOptions, SEQ_ID};
use super::QModel;
use crate::error::ModelError;
use crate::logprob::{python_sum, token_logprob};
use crate::romaji_full::{LineScore, LineScorer};

/// 採点のコンテキストの長さ（Python の `SarashinaScorer(context_size=512)`）
const SCORE_CONTEXT_TOKENS: u32 = 512;
const SCORE_CONTEXT: usize = SCORE_CONTEXT_TOKENS as usize;
/// 一度に評価するトークン数。全位置の logits（1トークンあたり語彙の数 × 4 バイト）の置き場がこの数で決まる
const SCORE_BATCH_TOKENS: u32 = 128;
pub(super) const SCORE_BATCH: usize = SCORE_BATCH_TOKENS as usize;
/// 一度に評価する最小のトークン数（足りなければ後ろに印を足す。16 以下だと計算の道筋が変わる）
const MIN_SCORE_TOKENS: usize = 32;
/// 1トークンのバイト数の上限の見積もり。Sarashina2.2 の語彙でいちばん長いトークンは 24 バイト（2026-11-26 に
/// 語彙 102400 個を調べた）。余裕を見て 32 にする
const MAX_TOKEN_BYTES: usize = 32;
/// 採点する行のバイト数の上限。これより長い行は、どう分けても `SCORE_CONTEXT` トークンを超える（Python の
/// `SarashinaScorer` でも「長すぎる」になる）ので、トークンにせずに「長すぎる」にする（数 MB の行をトークンにしない）
const MAX_SCORE_LINE_BYTES: usize = SCORE_CONTEXT * MAX_TOKEN_BYTES;
/// 語彙でいちばん長いトークン（バイト数）。eval/tests/test_romaji_full_judge.py が語彙から確かめる
const LONGEST_TOKEN_BYTES: usize = 24;
// いちばん長いトークンだけでできた行でも、上限を超えればコンテキストに入らない（BOS・EOS の 2 つを除いた数で比べる）
const _: () = assert!(MAX_SCORE_LINE_BYTES >= (SCORE_CONTEXT - 2) * LONGEST_TOKEN_BYTES);

/// 採点用のコンテキストの設定。
pub(super) fn scoring_params(options: &QModelOptions) -> LlamaContextParams {
    context_params(&ContextShape {
        context_size: SCORE_CONTEXT_TOKENS,
        sequences: 1,
        batch_size: SCORE_BATCH_TOKENS,
        ubatch_size: SCORE_BATCH_TOKENS,
        threads: options.threads,
        threads_batch: options.threads_batch,
        flash_attention: FlashAttention::Disabled,
        gpu: options.gpu,
    })
}

/// トークンにする前に「長すぎる」とわかる行か。わかるときは、少なくとも何トークンになるかを返す。
fn too_long_to_tokenize(line: &str) -> Option<usize> {
    (line.len() > MAX_SCORE_LINE_BYTES).then(|| line.len().div_ceil(MAX_TOKEN_BYTES))
}

fn as_index(token: LlamaToken) -> usize {
    usize::try_from(token.0).unwrap_or(usize::MAX)
}

/// 評価するトークンの数: `SCORE_BATCH` ずつに分けたどの塊も `MIN_SCORE_TOKENS` 以上になる長さ
/// （512 トークンまでの入力なら、足しても 512 を超えない）。
fn padded_length(length: usize) -> usize {
    let rest = length % SCORE_BATCH;
    if rest > 0 && rest < MIN_SCORE_TOKENS {
        length - rest + MIN_SCORE_TOKENS
    } else {
        length
    }
}

/// 評価するトークン: `tokens` の後ろに、最後のトークン（EOS）を `padded_length` まで足したもの。
fn padded(tokens: &[LlamaToken]) -> Vec<LlamaToken> {
    let mut fed = tokens.to_vec();
    if let Some(&last) = tokens.last() {
        fed.resize(padded_length(tokens.len()), last);
    }
    fed
}

/// `tokens` を位置 0 から評価し、`tokens[i + 1]` の対数確率を順に返す（長さ = トークン数 − 1）。
fn next_token_logprobs(
    context: &mut LlamaContext<'static>,
    batch: &mut LlamaBatch<'static>,
    tokens: &[LlamaToken],
) -> Result<Vec<f64>, ModelError> {
    context.clear_kv_cache();
    let mut picked = Vec::with_capacity(tokens.len().saturating_sub(1));
    for (chunk_index, chunk) in padded(tokens).chunks(SCORE_BATCH).enumerate() {
        let offset = chunk_index * SCORE_BATCH;
        batch.clear();
        for (index, &token) in chunk.iter().enumerate() {
            let position = i32::try_from(offset + index).map_err(|e| ModelError::llama("バッチ", e))?;
            batch
                .add(token, position, &[SEQ_ID], true)
                .map_err(|e| ModelError::llama("バッチ", e))?;
        }
        context.decode(batch).map_err(|e| ModelError::llama("採点", e))?;
        for index in 0..chunk.len() {
            let Some(&target) = tokens.get(offset + index + 1) else {
                break;
            };
            let row = i32::try_from(index).map_err(|e| ModelError::llama("logits", e))?;
            let logprob = token_logprob(context.get_logits_ith(row), as_index(target))
                .ok_or_else(|| ModelError::llama("対数確率", "語彙の外のトークン"))?;
            picked.push(logprob);
        }
    }
    Ok(picked)
}

impl QModel {
    /// BOS + 行のトークン + EOS と、行のトークン数。
    fn score_tokens(&self, line: &str) -> (Vec<LlamaToken>, usize) {
        let vocab = self.session.model().vocab();
        let body = vocab.tokenize(line.as_bytes(), false, false);
        let count = body.len();
        let mut tokens = Vec::with_capacity(count + 2);
        tokens.push(vocab.bos());
        tokens.extend(body);
        tokens.push(vocab.eos());
        (tokens, count)
    }
}

impl LineScorer for QModel {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        if line.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        if let Some(tokens) = too_long_to_tokenize(line) {
            return Err(ModelError::ContextOverflow {
                tokens,
                limit: SCORE_CONTEXT,
            });
        }
        let (tokens, count) = self.score_tokens(line);
        if tokens.len() > SCORE_CONTEXT {
            return Err(ModelError::ContextOverflow {
                tokens: tokens.len(),
                limit: SCORE_CONTEXT,
            });
        }
        let context = self
            .session
            .extra()
            .ok_or_else(|| ModelError::llama("採点", "採点のコンテキストがない"))?;
        let picked = next_token_logprobs(context, &mut self.score_batch, &tokens)?;
        let Some((&end, body)) = picked.split_last() else {
            return Err(ModelError::EmptyPrompt);
        };
        Ok(LineScore {
            log_prob: python_sum(body),
            tokens: count,
            chars: line.chars().count(),
            end_log_prob: end,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 判定役の採点のコンテキストも、GPU の指定に従う。
    #[test]
    fn the_scoring_context_follows_the_gpu_option() {
        for gpu in [false, true] {
            let options = QModelOptions {
                gpu,
                ..QModelOptions::default()
            };
            assert_eq!(scoring_params(&options).op_offload(), gpu);
        }
    }

    #[test]
    fn every_chunk_is_long_enough_and_the_context_is_not_exceeded() {
        for length in 1..=SCORE_CONTEXT {
            let padded = padded_length(length);
            assert!(padded >= length && padded <= SCORE_CONTEXT, "{length} → {padded}");
            let last_chunk = padded - (padded - 1) / SCORE_BATCH * SCORE_BATCH;
            assert!(last_chunk >= MIN_SCORE_TOKENS, "{length} → {padded}");
        }
    }

    #[test]
    fn only_lines_that_cannot_fit_whatever_the_tokens_are_rejected_before_tokenizing() {
        assert_eq!(too_long_to_tokenize(&"a".repeat(MAX_SCORE_LINE_BYTES)), None);
        let over = "a".repeat(MAX_SCORE_LINE_BYTES + 1);
        assert_eq!(too_long_to_tokenize(&over), Some(SCORE_CONTEXT + 1));
    }
}
