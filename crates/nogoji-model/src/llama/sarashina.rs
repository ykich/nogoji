//! 段階2 の方式Q（微調整した Sarashina2.2-1B の GGUF）。Python が使った llama-server と同じ入力と選び方にする。
//!
//! - プロンプト: Sarashina のテンプレート（`q_format::chat_prompt`）。BOS なし（GGUF の add_bos_token=false）
//! - 選び方: 貪欲法（温度 0、繰り返しの罰則なし）。同点は語彙の番号が小さいほう
//! - 止まる条件: 文末のトークン（EOG）が出る、上限 `max_tokens` に達する、コンテキストが埋まる、取り消される
//! - 毎回 KV キャッシュを空にしてから読む（Python は cache_prompt=false）
//! - 行の採点（行の対数確率。全文ローマ字の段階の判定役と、段階2 の変更を採点で戻す処理 `score_gate` が使う）は、
//!   生成とは別の小さなコンテキストで行う（[`score`]）。そのコンテキストは、読み込みで頼まれたときだけ作る
//!   （`Proofreader` はいつも頼む）。作れない・温めの採点に失敗したときは採点を切り（[`JudgeStatus::Disabled`]）、
//!   生成はそのまま使える

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::token::LlamaToken;

use super::{argmax, context_params, model_params, ContextShape, ModelSession, QModelOptions, SEQ_ID};
use crate::error::ModelError;
use crate::proofreader::WARMUP_TEXT;
use crate::q_format::PromptPart;
use crate::romaji_full::{LineScore, LineScorer};
use crate::stage2::{FinishReason, Generation, TextGenerator};

mod score;

/// 行の採点（全文ローマ字の段階の判定役と、段階2 の変更を採点で戻す処理が使う）の、読み込んだときの状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgeStatus {
    /// 採点のコンテキストを作らなかった（段階2 を読み込まない設定）
    NotLoaded,
    /// 採点できる
    Ready,
    /// 採点のコンテキストを作ろうとしたが使えない。判定役も採点で戻す処理も通さない（段階2 はそのまま動く）
    Disabled(JudgeDisabled),
}

/// 判定役を切った理由の種類（記録に残すのは種類だけ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgeDisabled {
    /// 採点のコンテキストを作れなかった
    Context,
    /// 温めの採点に失敗した
    WarmUp,
}

impl JudgeDisabled {
    pub fn as_str(self) -> &'static str {
        match self {
            JudgeDisabled::Context => "context",
            JudgeDisabled::WarmUp => "warm-up",
        }
    }
}

/// 採点のコンテキストを作った結果と、温めの採点から、判定役の状態を決める（作れなければ温めない）。
fn scoring_status(
    created: Result<(), ModelError>,
    warm_up: impl FnOnce() -> Result<LineScore, ModelError>,
) -> JudgeStatus {
    if created.is_err() {
        return JudgeStatus::Disabled(JudgeDisabled::Context);
    }
    match warm_up() {
        Ok(_) => JudgeStatus::Ready,
        Err(_) => JudgeStatus::Disabled(JudgeDisabled::WarmUp),
    }
}

pub(crate) struct QModel {
    /// 1つ目のコンテキストは生成用、2つ目は判定役の採点用（`score::scoring_params`。頼まれて作れたときだけ）
    session: ModelSession,
    batch: LlamaBatch<'static>,
    /// 採点用のバッチ（`score::SCORE_BATCH` トークンまで）
    score_batch: LlamaBatch<'static>,
    context_size: usize,
    batch_size: usize,
    judge: JudgeStatus,
}

/// 方式Q のコンテキストの形。
fn context_shape(options: &QModelOptions) -> ContextShape {
    ContextShape {
        context_size: options.context_size,
        sequences: 1,
        batch_size: options.batch_size,
        ubatch_size: options.ubatch_size,
        threads: options.threads,
        threads_batch: options.threads_batch,
        flash_attention: options.flash_attention,
        gpu: options.gpu,
    }
}

impl QModel {
    /// 読み込む。`scoring` なら判定役の採点のコンテキストも作って温める（失敗しても読み込みは失敗しない）。
    pub(crate) fn load(path: &Path, options: &QModelOptions, scoring: bool) -> Result<Self, ModelError> {
        let params = model_params(options.gpu)?;
        let session = ModelSession::load(path, &params, context_params(&context_shape(options)))?;
        let batch_size = usize::try_from(options.batch_size).map_err(|e| ModelError::llama("設定", e))?;
        let mut model = Self {
            session,
            batch: LlamaBatch::new(batch_size, 1),
            score_batch: LlamaBatch::new(score::SCORE_BATCH, 1),
            context_size: usize::try_from(options.context_size).map_err(|e| ModelError::llama("設定", e))?,
            batch_size,
            judge: JudgeStatus::NotLoaded,
        };
        if scoring {
            model.enable_scoring(options);
        }
        Ok(model)
    }

    /// 採点のコンテキストを作り、1行採点して温める。どちらかが失敗したら、コンテキストを解放して判定役を切る。
    fn enable_scoring(&mut self, options: &QModelOptions) {
        let created = self.session.add_extra(score::scoring_params(options));
        self.judge = scoring_status(created, || self.score_line(WARMUP_TEXT));
        if self.judge != JudgeStatus::Ready {
            self.session.drop_extra();
        }
    }

    /// 判定役の状態（読み込んだときに決まる）。
    pub(crate) fn judge_status(&self) -> JudgeStatus {
        self.judge
    }

    /// プロンプトをトークンにする。印は特殊トークンとして1つずつ、文は特殊トークンを解釈せずに。
    fn tokenize_prompt(&self, prompt: &[PromptPart]) -> Result<Vec<LlamaToken>, ModelError> {
        let vocab = self.session.model().vocab();
        let mut tokens = Vec::new();
        for part in prompt {
            match part {
                PromptPart::Special(mark) => {
                    let special = vocab.tokenize(mark.as_bytes(), false, true);
                    if special.len() != 1 {
                        return Err(ModelError::llama("トークン化", format!("{mark} が1トークンにならない")));
                    }
                    tokens.extend(special);
                }
                PromptPart::Text(text) => tokens.extend(vocab.tokenize(text.as_bytes(), false, false)),
            }
        }
        Ok(tokens)
    }
}

/// 生成のあいだ使う、モデル・コンテキスト・バッチの組。
struct Decoder<'s> {
    model: &'s LlamaModel,
    context: &'s mut LlamaContext<'static>,
    batch: &'s mut LlamaBatch<'static>,
    batch_size: usize,
    cancel: &'s AtomicBool,
}

/// プロンプトと出力の上限が、コンテキストに収まるか。収まらない行は、出力を途中で切らずに「長すぎる」として扱う。
fn fits_context(prompt_tokens: usize, max_tokens: usize, context_size: usize) -> bool {
    prompt_tokens + max_tokens <= context_size
}

impl Decoder<'_> {
    /// `tokens` を位置 `start` から評価する。`n_batch` ずつに分け、最後のトークンの logits だけを求める。
    /// 分けた塊の前ごとに取り消しを確かめ、取り消されていたら `Ok(false)` を返す。
    fn feed(&mut self, start: usize, tokens: &[LlamaToken]) -> Result<bool, ModelError> {
        let total = tokens.len();
        for (chunk_index, chunk) in tokens.chunks(self.batch_size).enumerate() {
            if self.cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            self.batch.clear();
            let offset = chunk_index * self.batch_size;
            for (index, &token) in chunk.iter().enumerate() {
                let position = i32::try_from(start + offset + index).map_err(|e| ModelError::llama("バッチ", e))?;
                let wants_logits = offset + index + 1 == total;
                self.batch
                    .add(token, position, &[SEQ_ID], wants_logits)
                    .map_err(|e| ModelError::llama("バッチ", e))?;
            }
            self.context
                .decode(self.batch)
                .map_err(|e| ModelError::llama("評価", e))?;
        }
        Ok(true)
    }

    /// 直前に評価した最後のトークンの次に来る、いちばん確率の高いトークン。
    fn next_token(&self) -> Result<LlamaToken, ModelError> {
        // `feed` は最後の塊の最後のトークンだけ logits を求める。バッチには最後の塊が残っているので、
        // その最後の位置（n_tokens - 1）が、logits を持つただ1つの位置になる
        let last = self.batch.n_tokens() - 1;
        argmax(self.context.get_logits_ith(last)).ok_or_else(|| ModelError::llama("選択", "logits が空"))
    }
}

fn piece_bytes(model: &LlamaModel, token: LlamaToken, output: &mut Vec<u8>) {
    // 特殊トークンは文字にしない（llama-server の既定と同じ）
    model.vocab().token_to_piece_into(token, output, false, None);
}

impl TextGenerator for QModel {
    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        if self.session.has_extra() {
            Some(self)
        } else {
            None
        }
    }

    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        Ok(self
            .session
            .model()
            .vocab()
            .tokenize(text.as_bytes(), false, false)
            .len())
    }

    fn generate(
        &mut self,
        prompt: &[PromptPart],
        max_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Generation, ModelError> {
        let tokens = self.tokenize_prompt(prompt)?;
        if tokens.is_empty() {
            return Err(ModelError::EmptyPrompt);
        }
        if !fits_context(tokens.len(), max_tokens, self.context_size) {
            return Err(ModelError::ContextOverflow {
                tokens: tokens.len() + max_tokens,
                limit: self.context_size,
            });
        }
        let (model, context) = self.session.parts();
        context.clear_kv_cache();
        let mut decoder = Decoder {
            model,
            context,
            batch: &mut self.batch,
            batch_size: self.batch_size,
            cancel,
        };
        let (text, finish, completion_tokens) = if decoder.feed(0, &tokens)? {
            generate_loop(&mut decoder, tokens.len(), max_tokens)?
        } else {
            (String::new(), FinishReason::Cancelled, 0)
        };
        Ok(Generation {
            text,
            finish,
            prompt_tokens: tokens.len(),
            completion_tokens,
        })
    }
}

fn generate_loop(
    decoder: &mut Decoder,
    prompt_length: usize,
    limit: usize,
) -> Result<(String, FinishReason, usize), ModelError> {
    let mut bytes = Vec::new();
    let mut generated = 0;
    let finish = loop {
        if decoder.cancel.load(Ordering::Relaxed) {
            break FinishReason::Cancelled;
        }
        if generated >= limit {
            break FinishReason::Length;
        }
        let token = decoder.next_token()?;
        if decoder.model.vocab().is_eog(token) {
            break FinishReason::Stop;
        }
        piece_bytes(decoder.model, token, &mut bytes);
        generated += 1;
        if generated < limit && !decoder.feed(prompt_length + generated - 1, &[token])? {
            break FinishReason::Cancelled;
        }
    };
    Ok((String::from_utf8_lossy(&bytes).into_owned(), finish, generated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_context_follows_the_gpu_option() {
        for gpu in [false, true] {
            let shape = context_shape(&QModelOptions {
                gpu,
                ..QModelOptions::default()
            });
            assert_eq!(shape.gpu, gpu);
            assert_eq!(context_params(&shape).op_offload(), gpu);
        }
    }

    #[test]
    fn a_line_fits_only_when_prompt_and_output_limit_fit_together() {
        assert!(fits_context(100, 214, 4096));
        assert!(fits_context(4000, 96, 4096));
        assert!(!fits_context(4000, 97, 4096));
    }

    fn score() -> Result<LineScore, ModelError> {
        Ok(LineScore {
            log_prob: -1.0,
            tokens: 1,
            chars: 1,
            end_log_prob: 0.0,
        })
    }

    #[test]
    fn the_judge_is_ready_only_when_the_context_is_made_and_warmed_up() {
        assert_eq!(scoring_status(Ok(()), score), JudgeStatus::Ready);
        assert_eq!(
            scoring_status(Ok(()), || Err(ModelError::EmptyPrompt)),
            JudgeStatus::Disabled(JudgeDisabled::WarmUp)
        );
        // 作れなかったら温めない
        let status = scoring_status(Err(ModelError::EmptyPrompt), || panic!("温めない"));
        assert_eq!(status, JudgeStatus::Disabled(JudgeDisabled::Context));
    }
}
