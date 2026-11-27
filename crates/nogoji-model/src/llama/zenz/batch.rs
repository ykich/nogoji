//! 同じプロンプトに続く複数の出力を、系列を分けて1回の評価にまとめて採点する（romaji 段階の候補の採点）。
//!
//! 段階1 とは別の、2つ目のコンテキスト（系列 32、unified KV）で行う。段階1 の数値には影響しない。
//! プロンプトは系列 0 で1回だけ評価し、その KV を各系列に写す（unified KV なので写すのは印だけ）。
//! 出力ごとの対数確率の式と足す順番は `score_outputs` と同じ。違うのは、1回の評価に入れるトークンの組み合わせだけ
//! （そのため点数は、まとめないときと小数点以下3桁目あたりで違うことがある）。

use std::sync::atomic::{AtomicBool, Ordering};

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;

use super::{ZenzModel, CONTEXT_SIZE};
use crate::error::ModelError;
use crate::logprob::{log_softmax, token_logprob};

/// 同時に持つ系列の数（系列 0 はプロンプト用。続きは 1〜SEQUENCES-1 に入れる）
pub(super) const SEQUENCES: u32 = 32;
const PROMPT_SEQ: i32 = 0;

fn as_index(token: LlamaToken) -> usize {
    usize::try_from(token.0).unwrap_or(usize::MAX)
}

fn llama<E: std::fmt::Display>(operation: &'static str) -> impl Fn(E) -> ModelError {
    move |error| ModelError::llama(operation, error)
}

/// 出力を、1回の評価に入る分ずつに分ける（入れる順は元の順。KV の空きと系列の数で区切る）。
fn pack(prompt_length: usize, encoded: &[Vec<LlamaToken>]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut used = prompt_length;
    let max_outputs = (SEQUENCES - 1) as usize;
    for (index, tokens) in encoded.iter().enumerate() {
        if tokens.is_empty() {
            continue;
        }
        let full = current.len() == max_outputs || used + tokens.len() > CONTEXT_SIZE;
        if full && !current.is_empty() {
            groups.push(std::mem::take(&mut current));
            used = prompt_length;
        }
        used += tokens.len();
        current.push(index);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// プロンプトを系列 0 で評価し、次のトークンの対数確率（最後の行）を返す。全トークンの logits を求める（段階1 と同じ計算）。
fn decode_prompt(
    context: &mut LlamaContext<'static>,
    batch: &mut LlamaBatch<'static>,
    tokens: &[LlamaToken],
) -> Result<Vec<f64>, ModelError> {
    context.clear_kv_cache();
    batch.clear();
    for (position, &token) in tokens.iter().enumerate() {
        let position = i32::try_from(position).map_err(llama("バッチ"))?;
        batch
            .add(token, position, &[PROMPT_SEQ], true)
            .map_err(llama("バッチ"))?;
    }
    context.decode(batch).map_err(llama("評価"))?;
    let last = i32::try_from(tokens.len() - 1).map_err(llama("logits"))?;
    Ok(log_softmax(context.get_logits_ith(last)))
}

/// 1つの塊を評価し、出力ごとの、2番目以降のトークン（と終わりのトークン）の対数確率を順に返す。
fn score_group(
    context: &mut LlamaContext<'static>,
    batch: &mut LlamaBatch<'static>,
    prompt_length: usize,
    outputs: &[&Vec<LlamaToken>],
    end_token: LlamaToken,
) -> Result<Vec<Vec<f64>>, ModelError> {
    let to = Some(u32::try_from(prompt_length).map_err(llama("系列の写し"))?);
    batch.clear();
    let mut rows: Vec<usize> = Vec::with_capacity(outputs.len());
    for (slot, tokens) in outputs.iter().enumerate() {
        let seq = i32::try_from(slot + 1).map_err(llama("系列"))?;
        context
            .kv_cache_seq_cp(PROMPT_SEQ, seq, Some(0), to)
            .map_err(llama("系列の写し"))?;
        rows.push(usize::try_from(batch.n_tokens()).map_err(llama("バッチ"))?);
        for (offset, &token) in tokens.iter().enumerate() {
            let position = i32::try_from(prompt_length + offset).map_err(llama("バッチ"))?;
            batch.add(token, position, &[seq], true).map_err(llama("バッチ"))?;
        }
    }
    context.decode(batch).map_err(llama("評価"))?;
    let mut logprobs = Vec::with_capacity(outputs.len());
    for (tokens, &row) in outputs.iter().zip(&rows) {
        let targets = tokens.iter().skip(1).copied().chain([end_token]);
        let mut values = Vec::with_capacity(tokens.len());
        for (offset, target) in targets.enumerate() {
            let index = i32::try_from(row + offset).map_err(llama("logits"))?;
            let value = token_logprob(context.get_logits_ith(index), as_index(target))
                .ok_or_else(|| ModelError::llama("対数確率", "語彙の外のトークン"))?;
            values.push(value);
        }
        logprobs.push(values);
    }
    for slot in 0..outputs.len() {
        let seq = i32::try_from(slot + 1).map_err(llama("系列"))?;
        context.kv_cache_seq_rm(seq, None, None).map_err(llama("系列の削除"))?;
    }
    Ok(logprobs)
}

/// 続きのトークン列ごとに、最後のトークンの次の対数確率を求める（系列を分けて1回の評価にまとめる）。
fn last_rows(
    context: &mut LlamaContext<'static>,
    batch: &mut LlamaBatch<'static>,
    prompt_length: usize,
    pending: &[&[LlamaToken]],
    cancel: &AtomicBool,
) -> Result<Option<Vec<Vec<f64>>>, ModelError> {
    let mut rows = Vec::with_capacity(pending.len());
    let owned: Vec<Vec<LlamaToken>> = pending.iter().map(|tokens| tokens.to_vec()).collect();
    for indices in pack(prompt_length, &owned) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let group: Vec<&[LlamaToken]> = indices.iter().map(|&index| pending[index]).collect();
        let to = Some(u32::try_from(prompt_length).map_err(llama("系列の写し"))?);
        batch.clear();
        let mut lasts = Vec::with_capacity(group.len());
        for (slot, tokens) in group.iter().enumerate() {
            let seq = i32::try_from(slot + 1).map_err(llama("系列"))?;
            context
                .kv_cache_seq_cp(PROMPT_SEQ, seq, Some(0), to)
                .map_err(llama("系列の写し"))?;
            for (offset, &token) in tokens.iter().enumerate() {
                let position = i32::try_from(prompt_length + offset).map_err(llama("バッチ"))?;
                batch.add(token, position, &[seq], true).map_err(llama("バッチ"))?;
            }
            lasts.push(batch.n_tokens() - 1);
        }
        context.decode(batch).map_err(llama("評価"))?;
        for &last in &lasts {
            rows.push(log_softmax(context.get_logits_ith(last)));
        }
        for slot in 0..group.len() {
            let seq = i32::try_from(slot + 1).map_err(llama("系列"))?;
            context.kv_cache_seq_rm(seq, None, None).map_err(llama("系列の削除"))?;
        }
    }
    Ok(Some(rows))
}

/// 各出力の、最初のトークン（空なら終わりのトークン）の対数確率。点数の足し始め。
fn first_scores(first: &[f64], encoded: &[Vec<LlamaToken>], end_token: LlamaToken) -> Result<Vec<f64>, ModelError> {
    encoded
        .iter()
        .map(|tokens| {
            let target = tokens.first().copied().unwrap_or(end_token);
            first
                .get(as_index(target))
                .copied()
                .ok_or_else(|| ModelError::llama("対数確率", "語彙の外のトークン"))
        })
        .collect()
}

impl ZenzModel {
    /// ビーム探索を2つ目のコンテキストで行う。生きている候補（最大 width 個）を1回の評価にまとめる。
    pub(super) fn beam_batched(
        &mut self,
        prompt: &str,
        width: usize,
        max_new_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<super::Beam>>, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let prompt_tokens = self.encode(prompt);
        if prompt_tokens.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        if prompt_tokens.len() >= CONTEXT_SIZE {
            return Err(ModelError::ContextOverflow {
                tokens: prompt_tokens.len(),
                limit: CONTEXT_SIZE,
            });
        }
        let end_token = self.end_token;
        let prompt_length = prompt_tokens.len();
        let batch = &mut self.scoring_batch;
        let context = self
            .session
            .extra()
            .ok_or_else(|| ModelError::llama("採点", "2つ目のコンテキストがない"))?;
        let first = decode_prompt(context, batch, &prompt_tokens)?;
        super::beam_search(&first, width, max_new_tokens, end_token, |pending| {
            // Python と同じく、候補1つ（プロンプト + 候補のトークン）が入らないときだけ「長すぎる」
            let longest = pending.iter().map(|t| t.len()).max().unwrap_or(0);
            if prompt_length + longest > CONTEXT_SIZE {
                return Err(ModelError::ContextOverflow {
                    tokens: prompt_length + longest,
                    limit: CONTEXT_SIZE,
                });
            }
            last_rows(context, batch, prompt_length, pending, cancel)
        })
    }

    /// `score_outputs` と同じ点数を、まとめた評価で求める。取り消されたら `Ok(None)`。
    pub(super) fn score_batched(
        &mut self,
        prompt: &str,
        outputs: &[&str],
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<f64>>, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let prompt_tokens = self.encode(prompt);
        if prompt_tokens.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        let encoded: Vec<Vec<LlamaToken>> = outputs.iter().map(|o| self.encode(o)).collect();
        // Python と同じく、プロンプト、またはどれか1つの続きが入らなければ、全体を「長すぎる」にする
        let longest = encoded.iter().map(Vec::len).max().unwrap_or(0);
        if prompt_tokens.len() >= CONTEXT_SIZE || prompt_tokens.len() + longest > CONTEXT_SIZE {
            return Err(ModelError::ContextOverflow {
                tokens: prompt_tokens.len() + longest,
                limit: CONTEXT_SIZE,
            });
        }
        let end_token = self.end_token;
        let batch = &mut self.scoring_batch;
        let context = self
            .session
            .extra()
            .ok_or_else(|| ModelError::llama("採点", "2つ目のコンテキストがない"))?;
        let first = decode_prompt(context, batch, &prompt_tokens)?;
        let mut scores = first_scores(&first, &encoded, end_token)?;
        for group in pack(prompt_tokens.len(), &encoded) {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let members: Vec<&Vec<LlamaToken>> = group.iter().map(|&index| &encoded[index]).collect();
            let logprobs = score_group(context, batch, prompt_tokens.len(), &members, end_token)?;
            for (&index, values) in group.iter().zip(logprobs) {
                // 足す順番は score_outputs と同じ（先頭のトークンから順に）
                for value in values {
                    scores[index] += value;
                }
            }
        }
        Ok(Some(scores))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(lengths: &[usize]) -> Vec<Vec<LlamaToken>> {
        lengths.iter().map(|&n| vec![LlamaToken(1); n]).collect()
    }

    #[test]
    fn packing_keeps_order_and_respects_sequences_and_cells() {
        // 31 個ずつ（系列 0 はプロンプト）。空の出力は評価しない
        let many = tokens(&[2; 40]);
        let groups = pack(10, &many);
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![31, 9]);
        let with_empty = tokens(&[3, 0, 3]);
        assert_eq!(pack(10, &with_empty), vec![vec![0, 2]]);
        // KV の空きで区切る（プロンプト 1000 + 20 + 20 は 1024 を超える）
        let long = tokens(&[20, 20]);
        assert_eq!(pack(1000, &long), vec![vec![0], vec![1]]);
    }
}
