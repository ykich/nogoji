//! 1字ずつに割れた漢字を直す処理（`split_kanji`）の試験の偽物。文はすべてこの試験のために作ったもの。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_model::q_format::PromptPart;
use nogoji_model::romaji_full::{LineScore, LineScorer};
use nogoji_model::zenz_text::{INPUT_TAG, OUTPUT_TAG};
use nogoji_model::{Generation, KanaKanjiModel, ModelError, TextGenerator};

use super::{FakeGenerator, FakeZenz};

fn prompt_reading(prompt: &str) -> String {
    prompt
        .split(INPUT_TAG)
        .nth(1)
        .and_then(|rest| rest.split(OUTPUT_TAG).next())
        .unwrap_or_default()
        .to_string()
}

/// 貪欲法の出力を読みごとに決めた zenz（ほかは `FakeZenz` に任せる）。知らない読みは空を返す。
#[derive(Default)]
pub struct GreedyZenz {
    pub inner: FakeZenz,
    /// 読み（片仮名）→ 出力
    pub outputs: HashMap<String, String>,
    /// この読みは「プロンプトが長すぎる」ことにする
    pub overflow: Vec<String>,
    /// 貪欲法に渡したプロンプトと、出すトークンの上限
    pub greedy_calls: RefCell<Vec<(String, usize)>>,
    /// 貪欲法を1回呼んだら立てる取り消し
    pub cancel_after_greedy: Option<&'static AtomicBool>,
}

impl GreedyZenz {
    pub fn converting(pairs: &[(&str, &str)]) -> Self {
        Self {
            outputs: pairs.iter().map(|(r, o)| (r.to_string(), o.to_string())).collect(),
            ..Self::default()
        }
    }

    pub fn greedy_readings(&self) -> Vec<String> {
        self.greedy_calls
            .borrow()
            .iter()
            .map(|(prompt, _)| prompt_reading(prompt))
            .collect()
    }
}

impl KanaKanjiModel for GreedyZenz {
    fn score_outputs(&mut self, prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        self.inner.score_outputs(prompt, outputs)
    }

    fn beam(&mut self, prompt: &str, width: usize, max_new_tokens: usize) -> Result<Vec<(String, f64)>, ModelError> {
        self.inner.beam(prompt, width, max_new_tokens)
    }

    fn greedy(
        &mut self,
        prompt: &str,
        max_new_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<String>, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        self.greedy_calls
            .borrow_mut()
            .push((prompt.to_string(), max_new_tokens));
        if let Some(flag) = self.cancel_after_greedy {
            flag.store(true, Ordering::Relaxed);
        }
        let reading = prompt_reading(prompt);
        if self.overflow.contains(&reading) {
            return Err(ModelError::ContextOverflow {
                tokens: 2000,
                limit: 1024,
            });
        }
        Ok(Some(self.outputs.get(&reading).cloned().unwrap_or_default()))
    }
}

/// 採点の答え。
#[derive(Clone, Copy)]
pub enum Answer {
    Score(f64),
    /// 長すぎる行（採点のコンテキストに入らない）
    TooLong,
    /// llama.cpp の失敗（想定外の失敗）
    Fails,
}

/// 決めた行だけに答える採点。知らない行は試験の失敗にする（どの行を採点したかを確かめるため）。
pub struct TableScorer {
    pub answers: HashMap<String, Answer>,
    pub lines: Vec<String>,
}

impl TableScorer {
    pub fn new(answers: &[(&str, Answer)]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|(line, answer)| (line.to_string(), *answer))
                .collect(),
            lines: Vec::new(),
        }
    }
}

impl LineScorer for TableScorer {
    fn score_line(&mut self, line: &str) -> Result<LineScore, ModelError> {
        self.lines.push(line.to_string());
        let answer = *self
            .answers
            .get(line)
            .unwrap_or_else(|| panic!("決めていない行を採点した: {line:?}"));
        match answer {
            Answer::Score(log_prob) => Ok(LineScore {
                log_prob,
                tokens: 1,
                chars: line.chars().count(),
                end_log_prob: 0.0,
            }),
            Answer::TooLong => Err(ModelError::ContextOverflow {
                tokens: 600,
                limit: 512,
            }),
            Answer::Fails => Err(ModelError::Llama {
                operation: "採点",
                message: "偽の失敗".to_string(),
            }),
        }
    }
}

/// 入力をそのまま返す段階2 に、採点（`scorer` が `Some` のとき）を足したもの。
pub struct ScoringGenerator {
    pub inner: FakeGenerator<fn(&str) -> String>,
    pub scorer: Option<TableScorer>,
}

fn unchanged(line: &str) -> String {
    line.to_string()
}

impl ScoringGenerator {
    pub fn new(scorer: Option<TableScorer>) -> Self {
        Self {
            inner: FakeGenerator::new(unchanged as fn(&str) -> String),
            scorer,
        }
    }
}

impl TextGenerator for ScoringGenerator {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        self.inner.count_tokens(text)
    }

    fn generate(
        &mut self,
        prompt: &[PromptPart],
        max_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Generation, ModelError> {
        self.inner.generate(prompt, max_tokens, cancel)
    }

    fn line_scorer(&mut self) -> Option<&mut dyn LineScorer> {
        self.scorer.as_mut().map(|scorer| scorer as &mut dyn LineScorer)
    }
}
