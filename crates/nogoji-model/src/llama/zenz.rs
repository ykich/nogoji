//! 段階1 の zenz-v3.2-small。Python の `zenz_model.ZenzModel`（llama-cpp-python）と同じ計算をする。
//!
//! - GGUF の `tokenizer.ggml.pre` は "gpt2-small-japanese-char"。本家 llama.cpp は知らない名前なので "gpt-2" に読み替える
//! - BOS は付けない。特殊トークンも解釈しない（Python の `tokenize(add_bos=False, special=False)`）
//! - 出力の終わりは語彙の "</s>"（GGUF の eos_token_id は "<s>" を指していて、終わりには出ない）
//! - Python と同じく、プロンプトの全トークンの対数確率を計算する（logits_all=True と同じ計算量）

use std::os::raw::c_char;
use std::path::Path;
use std::pin::pin;

use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::kv_overrides::ParamOverrideValue;
use llama_cpp_2::token::LlamaToken;

use super::{context_params, model_params, ContextShape, ModelSession, ZenzOptions, SEQ_ID};
use crate::error::ModelError;
use crate::logprob::{log_softmax, token_logprob, top_indices};
use crate::stage1::KanaKanjiModel;
use crate::zenz_text::{beam_should_stop, normalize_for_model};

mod batch;

const PRE_TOKENIZER_KEY: &str = "tokenizer.ggml.pre";
const PRE_TOKENIZER_VALUE: &str = "gpt-2";
const END_TOKEN_TEXT: &str = "</s>";
/// モデルの位置埋め込みの数（config.json の n_positions）。これを超える入力は扱えない
const CONTEXT_TOKENS: u32 = 1024;
pub(crate) const CONTEXT_SIZE: usize = CONTEXT_TOKENS as usize;
/// kv override の文字列の長さ。llama.cpp の `llama_model_kv_override.val_str` が `char[128]` の固定長なので、
/// 終わりの NUL を含めて 128 バイトに収める
const KV_OVERRIDE_STR_LEN: usize = 128;

pub(crate) struct ZenzModel {
    session: ModelSession,
    batch: LlamaBatch<'static>,
    /// まとめた採点（2つ目のコンテキスト）用
    scoring_batch: LlamaBatch<'static>,
    end_token: LlamaToken,
}

/// 文字列の kv override の値を作る。llama-cpp-2 には変換の関数がないので、NUL で埋めた固定長の配列に書き写す。
fn override_str(value: &str) -> Result<ParamOverrideValue, ModelError> {
    let bytes = value.as_bytes();
    if bytes.len() >= KV_OVERRIDE_STR_LEN {
        return Err(ModelError::llama("kv override", format!("値が長すぎる: {value}")));
    }
    let mut buffer = [0 as c_char; KV_OVERRIDE_STR_LEN];
    for (slot, byte) in buffer.iter_mut().zip(bytes) {
        *slot = *byte as c_char;
    }
    Ok(ParamOverrideValue::Str(buffer))
}

fn as_index(token: LlamaToken) -> usize {
    usize::try_from(token.0).unwrap_or(usize::MAX)
}

/// 段階1 のコンテキストと、romaji 段階のまとめた採点の2つ目のコンテキストの形。
fn context_shapes(options: &ZenzOptions) -> (ContextShape, ContextShape) {
    let shape = ContextShape {
        context_size: CONTEXT_TOKENS,
        sequences: 1,
        batch_size: CONTEXT_TOKENS,
        ubatch_size: CONTEXT_TOKENS,
        threads: options.threads,
        threads_batch: options.threads_batch,
        flash_attention: options.flash_attention,
        gpu: options.gpu,
    };
    // romaji 段階のまとめた採点は、系列を分けた2つ目のコンテキストで行う（段階1 の数値を変えないため）
    let scoring = ContextShape {
        sequences: batch::SEQUENCES,
        ..shape
    };
    (shape, scoring)
}

impl ZenzModel {
    pub(crate) fn load(path: &Path, options: &ZenzOptions) -> Result<Self, ModelError> {
        let params = model_params(options.gpu)?;
        // append_kv_override は Pin<&mut Self> を求める（内部で自己参照のポインタを持つため）
        let mut params = pin!(params);
        let key = std::ffi::CString::new(PRE_TOKENIZER_KEY).map_err(|e| ModelError::llama("kv override", e))?;
        params
            .as_mut()
            .append_kv_override(&key, override_str(PRE_TOKENIZER_VALUE)?);
        let (shape, scoring) = context_shapes(options);
        let session =
            ModelSession::load_with_extra(path, &params, context_params(&shape), Some(context_params(&scoring)))?;
        let end_token = find_end_token(&session)?;
        Ok(Self {
            session,
            batch: LlamaBatch::new(CONTEXT_SIZE, 1),
            scoring_batch: LlamaBatch::new(CONTEXT_SIZE, 1),
            end_token,
        })
    }

    fn encode(&self, text: &str) -> Vec<LlamaToken> {
        let normalized = normalize_for_model(text);
        self.session
            .model()
            .vocab()
            .tokenize(normalized.as_bytes(), false, false)
    }

    fn decode_text(&self, tokens: &[LlamaToken]) -> String {
        let bytes = self.session.model().vocab().detokenize(tokens, false, false);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// 位置 `start` より後ろのキャッシュを捨て、`tokens` を `start` から評価する。
    ///
    /// logits は全トークン分を求める（Python の logits_all=True と同じ計算にして、数値をそろえる）。
    /// そのため、評価のあとは `tokens[i]` の次のトークンの logits を `logits(i)` で引ける。
    fn decode_from(&mut self, start: usize, tokens: &[LlamaToken]) -> Result<(), ModelError> {
        if tokens.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        if start + tokens.len() > CONTEXT_SIZE {
            return Err(ModelError::ContextOverflow {
                tokens: start + tokens.len(),
                limit: CONTEXT_SIZE,
            });
        }
        let (_, context) = self.session.parts();
        if start == 0 {
            context.clear_kv_cache();
        } else {
            let from = u32::try_from(start).map_err(|e| ModelError::llama("キャッシュの削除", e))?;
            context
                .kv_cache_seq_rm(SEQ_ID, Some(from), None)
                .map_err(|e| ModelError::llama("キャッシュの削除", e))?;
        }
        self.batch.clear();
        for (offset, &token) in tokens.iter().enumerate() {
            let position = i32::try_from(start + offset).map_err(|e| ModelError::llama("バッチ", e))?;
            self.batch
                .add(token, position, &[SEQ_ID], true)
                .map_err(|e| ModelError::llama("バッチ", e))?;
        }
        context
            .decode(&mut self.batch)
            .map_err(|e| ModelError::llama("評価", e))
    }

    /// 直前の `decode_from` の `index` 番目のトークンの次に来るトークンの logits。
    /// すべての位置で logits を求めているので、バッチの位置 `index` がそのまま使える。
    fn logits(&mut self, index: usize) -> Result<&[f32], ModelError> {
        let index = i32::try_from(index).map_err(|e| ModelError::llama("logits", e))?;
        let (_, context) = self.session.parts();
        Ok(context.get_logits_ith(index))
    }

    /// 位置 `index` の次のトークンが `target` である対数確率。
    fn target_logprob(&mut self, index: usize, target: LlamaToken) -> Result<f64, ModelError> {
        let logits = self.logits(index)?;
        token_logprob(logits, as_index(target)).ok_or_else(|| ModelError::llama("対数確率", "語彙の外のトークン"))
    }

    /// プロンプトを評価し、(プロンプトのトークン数, 次のトークンの対数確率) を返す。
    fn start(&mut self, prompt: &str) -> Result<(usize, Vec<f64>), ModelError> {
        let tokens = self.encode(prompt);
        if tokens.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        if tokens.len() >= CONTEXT_SIZE {
            return Err(ModelError::ContextOverflow {
                tokens: tokens.len(),
                limit: CONTEXT_SIZE,
            });
        }
        self.decode_from(0, &tokens)?;
        let last = log_softmax(self.logits(tokens.len() - 1)?);
        Ok((tokens.len(), last))
    }
}

fn find_end_token(session: &ModelSession) -> Result<LlamaToken, ModelError> {
    let vocab = session.model().vocab();
    vocab
        .tokens()
        .find(|&token| {
            vocab
                .text(token)
                .is_some_and(|text| text.to_bytes() == END_TOKEN_TEXT.as_bytes())
        })
        .ok_or_else(|| ModelError::llama("語彙", format!("{END_TOKEN_TEXT} がない")))
}

type Beam = (Vec<LlamaToken>, f64);

impl ZenzModel {
    /// 出力1つの対数確率（終わりのトークンまで）。足す順番は Python と同じく、先頭のトークンから。
    fn score_one(&mut self, prompt_length: usize, first: &[f64], output: &str) -> Result<f64, ModelError> {
        let tokens = self.encode(output);
        let targets: Vec<LlamaToken> = tokens.iter().copied().chain([self.end_token]).collect();
        let mut logprobs = vec![first
            .get(as_index(targets[0]))
            .copied()
            .ok_or_else(|| ModelError::llama("対数確率", "語彙の外のトークン"))?];
        if !tokens.is_empty() {
            self.decode_from(prompt_length, &tokens)?;
            for (index, &target) in targets.iter().enumerate().skip(1) {
                logprobs.push(self.target_logprob(index - 1, target)?);
            }
        }
        Ok(logprobs.iter().sum())
    }
}

/// ビーム探索（Python の `ZenzModel.beam` と同じ手順）。`rows` は、続きのトークン列ごとに「次のトークンの対数確率」を返す。
///
/// 1段ごとに、生きている候補の行をまとめて `rows` に頼む（まとめ方は呼び出し側が決める）。
///
/// `rows` が `Ok(None)` を返したら（取り消し）、探索をやめて `Ok(None)` を返す。
pub(super) fn beam_search<F>(
    first: &[f64],
    width: usize,
    max_new_tokens: usize,
    end_token: LlamaToken,
    mut rows: F,
) -> Result<Option<Vec<Beam>>, ModelError>
where
    F: FnMut(&[&[LlamaToken]]) -> Result<Option<Vec<Vec<f64>>>, ModelError>,
{
    let mut beams: Vec<Beam> = vec![(Vec::new(), 0.0)];
    let mut finished: Vec<Beam> = Vec::new();
    for _ in 0..=max_new_tokens {
        let pending: Vec<&[LlamaToken]> = beams
            .iter()
            .filter(|b| !b.0.is_empty())
            .map(|b| b.0.as_slice())
            .collect();
        let Some(computed) = rows(&pending)? else {
            return Ok(None);
        };
        let expanded = expand_beams(first, &beams, computed, width)?;
        beams = Vec::new();
        for candidate in expanded {
            if candidate.0.last() == Some(&end_token) {
                finished.push(candidate);
            } else {
                beams.push(candidate);
            }
        }
        let live: Vec<f64> = beams.iter().map(|b| b.1).collect();
        let done: Vec<f64> = finished.iter().map(|b| b.1).collect();
        if beam_should_stop(&live, &done, width) {
            break;
        }
    }
    finished.sort_by(|a, b| b.1.total_cmp(&a.1));
    finished.truncate(width);
    Ok(Some(finished))
}

/// ビームを1段伸ばす（候補ごとに上位 width 個のトークンを足し、全体の上位 width 個を残す）。
fn expand_beams(first: &[f64], beams: &[Beam], computed: Vec<Vec<f64>>, width: usize) -> Result<Vec<Beam>, ModelError> {
    let mut computed = computed.into_iter();
    let mut expanded: Vec<Beam> = Vec::new();
    for (tokens, score) in beams {
        let row = if tokens.is_empty() {
            first.to_vec()
        } else {
            computed
                .next()
                .ok_or_else(|| ModelError::llama("ビーム", "行が足りない"))?
        };
        for index in top_indices(&row, width) {
            let token = LlamaToken(i32::try_from(index).map_err(|e| ModelError::llama("ビーム", e))?);
            let mut next = tokens.clone();
            next.push(token);
            expanded.push((next, score + row[index]));
        }
    }
    expanded.sort_by(|a, b| b.1.total_cmp(&a.1));
    expanded.truncate(width);
    Ok(expanded)
}

/// いちばん大きい値の番号（同じ値なら小さい番号。numpy の `argmax` と同じ）。
fn first_argmax(row: &[f64]) -> Result<LlamaToken, ModelError> {
    let mut best: Option<usize> = None;
    for (index, value) in row.iter().enumerate() {
        if best.map_or(true, |b| *value > row[b]) {
            best = Some(index);
        }
    }
    let index = best.ok_or_else(|| ModelError::llama("貪欲法", "語彙が空"))?;
    Ok(LlamaToken(
        i32::try_from(index).map_err(|e| ModelError::llama("貪欲法", e))?,
    ))
}

impl ZenzModel {
    /// 終わりまで出力できた候補を、表記に戻す（壊れた文字を含むものは捨てる）。
    fn beam_texts(&self, finished: &[Beam]) -> Vec<(String, f64)> {
        finished
            .iter()
            .map(|(tokens, score)| (self.decode_text(&tokens[..tokens.len() - 1]), *score))
            .filter(|(text, _)| !text.contains(char::REPLACEMENT_CHARACTER))
            .collect()
    }
}

impl KanaKanjiModel for ZenzModel {
    fn score_outputs(&mut self, prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        let (prompt_length, first) = self.start(prompt)?;
        let mut scores = Vec::with_capacity(outputs.len());
        for output in outputs {
            scores.push(self.score_one(prompt_length, &first, output)?);
        }
        Ok(scores)
    }

    /// 同じプロンプトの続きを、系列を分けて1回の評価にまとめて採点する（romaji 段階の候補の採点）。
    /// 点数は `score_outputs` と同じ式。取り消しは、まとめた評価の合間で確かめる。
    fn score_outputs_cancellable(
        &mut self,
        prompt: &str,
        outputs: &[&str],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<Vec<f64>>, ModelError> {
        self.score_batched(prompt, outputs, cancel)
    }

    fn beam(&mut self, prompt: &str, width: usize, max_new_tokens: usize) -> Result<Vec<(String, f64)>, ModelError> {
        let (prompt_length, first) = self.start(prompt)?;
        let end_token = self.end_token;
        // 段階1 の手順: 候補ごとにプロンプトの直後まで巻き戻して、候補の全トークンを評価し直す（1候補ずつ）
        let finished = beam_search(&first, width, max_new_tokens, end_token, |pending| {
            let mut rows = Vec::with_capacity(pending.len());
            for tokens in pending {
                self.decode_from(prompt_length, tokens)?;
                rows.push(log_softmax(self.logits(tokens.len() - 1)?));
            }
            Ok(Some(rows))
        })?
        .unwrap_or_default();
        Ok(self.beam_texts(&finished))
    }

    /// 全文ローマ字の段階の変換（Python の `ZenzModel.greedy` と同じ手順）。1トークンずつ評価する（主のコンテキスト）。
    /// 取り消しは、トークンごとに確かめる。
    fn greedy(
        &mut self,
        prompt: &str,
        max_new_tokens: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<String>, ModelError> {
        let (prompt_length, mut row) = self.start(prompt)?;
        let mut tokens: Vec<LlamaToken> = Vec::new();
        while tokens.len() < max_new_tokens && prompt_length + tokens.len() < CONTEXT_SIZE {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(None);
            }
            let token = first_argmax(&row)?;
            if token == self.end_token {
                break;
            }
            tokens.push(token);
            self.decode_from(prompt_length + tokens.len() - 1, &[token])?;
            row = log_softmax(self.logits(0)?);
        }
        Ok(Some(self.decode_text(&tokens)))
    }

    /// romaji 段階の仮名漢字変換。生きている候補を、系列を分けて1回の評価にまとめる（2つ目のコンテキスト）。
    /// 取り消しは、ビームの一歩ごとと、まとめた評価の塊ごとに確かめる。
    fn beam_for_conversion(
        &mut self,
        prompt: &str,
        width: usize,
        max_new_tokens: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<Vec<(String, f64)>>, ModelError> {
        let finished = self.beam_batched(prompt, width, max_new_tokens, cancel)?;
        Ok(finished.map(|finished| self.beam_texts(&finished)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 段階1 のコンテキストも、romaji の採点の2つ目のコンテキストも、GPU の指定に従う。
    #[test]
    fn both_contexts_follow_the_gpu_option() {
        for gpu in [false, true] {
            let options = ZenzOptions {
                gpu,
                ..ZenzOptions::default()
            };
            let (main, scoring) = context_shapes(&options);
            assert_eq!((main.gpu, scoring.gpu), (gpu, gpu));
            assert_eq!(scoring.sequences, batch::SEQUENCES);
            assert_eq!(context_params(&main).op_offload(), gpu);
            assert_eq!(context_params(&scoring).op_offload(), gpu);
        }
    }

    #[test]
    fn beam_search_stops_when_the_rows_report_a_cancellation() {
        // 1歩目（候補はまだ空）の行を頼んだところで取り消す
        let first = vec![-0.1, -0.2, -5.0];
        let mut steps = 0;
        let result = beam_search(&first, 2, 5, LlamaToken(0), |_pending| {
            steps += 1;
            Ok(None)
        });
        assert!(matches!(result, Ok(None)));
        assert_eq!(steps, 1);
    }

    #[test]
    fn beam_search_finishes_without_cancellation() {
        let first = vec![-0.1, -0.2, -5.0];
        let result = beam_search(&first, 2, 3, LlamaToken(0), |pending| {
            Ok(Some(pending.iter().map(|_| vec![-0.3, -2.0, -9.0]).collect()))
        });
        let finished = result.ok().flatten().unwrap_or_default();
        assert!(!finished.is_empty() && finished.iter().all(|(tokens, _)| tokens.last() == Some(&LlamaToken(0))));
    }
}
