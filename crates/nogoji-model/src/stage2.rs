//! 段階2（方式Q）: 入力を行ごとに分けてモデルに通し、元の区切りでつなぎ直す。Python の `q_infer.split_request` と同じ。
//!
//! - 改行、空行、行頭・行末の空白はモデルに通さず、そのまま残す（分け方は `nogoji_core::split_pieces`）
//! - モデルの出力の前後の空白と改行は外す（元の入力のものを付け直すため）
//! - コンテキストに入らない行と、モデルが何も返さなかった行は、入力のまま残して `skipped_lines` に入れる（黙って消さない）

use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{split_pieces, SplitMode};
use serde::Serialize;

use crate::error::{ModelError, ProofreadError};
use crate::q_format::{chat_prompt, max_tokens_for, py_strip, strip_eos, PromptPart};
use crate::romaji_full::LineScorer;

/// 生成が止まった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// 文末の印が出た
    Stop,
    /// 出力トークン数の上限に達した（出力が途中で切れている）
    Length,
    /// 呼び出し側が取り消した
    Cancelled,
}

impl FinishReason {
    /// Python（OpenAI 互換 API）の finish_reason と同じ名前。
    pub fn as_str(self) -> &'static str {
        match self {
            FinishReason::Stop => "stop",
            FinishReason::Length => "length",
            FinishReason::Cancelled => "cancelled",
        }
    }
}

/// 1回の生成の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generation {
    /// 文末の印は含まない
    pub text: String,
    pub finish: FinishReason,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
}

/// 段階2 のモデルに求める操作。
pub trait TextGenerator {
    /// 文のトークン数（BOS なし）。出力トークン数の上限を決めるのに使う。
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError>;
    /// 貪欲法で生成する。`cancel` はトークンごとに確かめ、立っていたら `FinishReason::Cancelled` で返す。
    fn generate(
        &mut self,
        prompt: &[PromptPart],
        max_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Generation, ModelError>;
    /// 行の採点（同じモデルの別のコンテキスト）。全文ローマ字の段階の判定役と、段階2 の変更を採点で戻す処理
    /// （`score_gate`）が使う。採点できないモデルは `None`（どちらも通さない。既定）。
    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        None
    }
}

/// 段階2 で直さなかった（段階1 の出力のまま残した）行の理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// プロンプトと出力の上限の合計が、コンテキストに入らない
    TooLong,
    /// 中身のある行に、モデルが何も返さなかった（Python は例文ごと失敗にする。ここではその行だけ戻す）
    EmptyOutput,
}

/// 段階2 で直さなかった行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SkippedLine {
    /// 入力の何行目か（1 から。改行は LF・CRLF・CR のどれも1つと数える）
    pub line: usize,
    pub reason: SkipReason,
}

/// 段階2 の結果（行ごとの出力をつなぎ直したもの）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stage2Output {
    /// モデルの生の出力をつなぎ直した文（絞り込みの前）。直さなかった行は入力のまま
    pub text: String,
    /// どれかの行が上限で打ち切られたら `Length`
    pub finish_reason: FinishReason,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    /// モデルに通した断片の数
    pub split_count: usize,
    /// どれかの行で、末尾に文字として残った `</s>` を除いた
    pub eos_stripped: bool,
    /// 直さなかった行（行の順）
    pub skipped_lines: Vec<SkippedLine>,
}

fn is_line_break(piece: &str) -> bool {
    !piece.is_empty() && piece.chars().all(|ch| ch == '\n' || ch == '\r')
}

/// 段階2 を実行する。取り消しは行の前と、生成のトークンごとに確かめる。
///
/// 長すぎる行と、出力が空だった行は、入力のまま残して `skipped_lines` に入れる（全体は失敗にしない）。
pub fn run_stage2<G: TextGenerator>(
    generator: &mut G,
    text: &str,
    mode: SplitMode,
    cancel: &AtomicBool,
) -> Result<Stage2Output, ProofreadError> {
    let mut output = Stage2Output {
        text: String::new(),
        finish_reason: FinishReason::Stop,
        prompt_tokens: 0,
        completion_tokens: 0,
        split_count: 0,
        eos_stripped: false,
        skipped_lines: Vec::new(),
    };
    let mut line_number = 1;
    for piece in split_pieces(text, mode) {
        if !piece.send {
            line_number += usize::from(is_line_break(&piece.text));
            output.text.push_str(&piece.text);
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(ProofreadError::Cancelled);
        }
        match proofread_piece(generator, &piece.text, cancel)? {
            Some(line) => add_line(&mut output, &piece.text, line, line_number),
            None => skip(&mut output, &piece.text, line_number, SkipReason::TooLong),
        }
    }
    Ok(output)
}

fn skip(output: &mut Stage2Output, piece: &str, line: usize, reason: SkipReason) {
    output.text.push_str(piece);
    output.skipped_lines.push(SkippedLine { line, reason });
}

fn add_line(output: &mut Stage2Output, piece: &str, line: Generation, line_number: usize) {
    output.split_count += 1;
    output.prompt_tokens += line.prompt_tokens;
    output.completion_tokens += line.completion_tokens;
    if line.finish == FinishReason::Length {
        output.finish_reason = FinishReason::Length;
    }
    let (stripped, eos_stripped) = strip_eos(piece, &line.text);
    output.eos_stripped |= eos_stripped;
    // 前後の空白と改行は元の入力のものを付け直すので、モデルが足した分は外す
    let cleaned = py_strip(stripped);
    if cleaned.is_empty() {
        skip(output, piece, line_number, SkipReason::EmptyOutput);
    } else {
        output.text.push_str(cleaned);
    }
}

/// 1行をモデルに通す。コンテキストに入らなければ `None`。
fn proofread_piece<G: TextGenerator>(
    generator: &mut G,
    piece: &str,
    cancel: &AtomicBool,
) -> Result<Option<Generation>, ProofreadError> {
    let max_tokens = max_tokens_for(generator.count_tokens(piece)?);
    let generation = match generator.generate(&chat_prompt(piece), max_tokens, cancel) {
        Ok(generation) => generation,
        Err(ModelError::ContextOverflow { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if generation.finish == FinishReason::Cancelled {
        return Err(ProofreadError::Cancelled);
    }
    Ok(Some(generation))
}
