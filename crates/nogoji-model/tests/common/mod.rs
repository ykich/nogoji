//! 試験用の偽物のモデルと形態素解析。文はすべてこの試験のために作ったもの（データセットの文は使わない）。

#![allow(dead_code)]

pub mod split;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::{Morpheme, ReadingError};
use nogoji_model::q_format::{render, PromptPart};
use nogoji_model::zenz_text::{INPUT_TAG, OUTPUT_TAG};
use nogoji_model::{Analyzer, FinishReason, Generation, KanaKanjiModel, ModelError, TextGenerator};

/// 辞書の語を最長一致で拾う形態素解析。辞書にない字は1字ずつ、読みなしの語にする。
pub struct FakeAnalyzer {
    words: Vec<(String, String, Vec<String>)>,
    /// 真なら `dictionary_entries` で語を引ける（既定は引かない。ほかの試験の動きを変えないため）
    lookup: bool,
}

impl FakeAnalyzer {
    pub fn new(words: &[(&str, &str)]) -> Self {
        Self {
            words: words
                .iter()
                .map(|(surface, reading)| (surface.to_string(), reading.to_string(), vec!["名詞".to_string()]))
                .collect(),
            lookup: false,
        }
    }

    /// `dictionary_entries` で、表記がちょうど同じ語を (表記, 読み) で返すようにする。
    pub fn with_dictionary_lookup(mut self) -> Self {
        self.lookup = true;
        self
    }

    pub fn with_proper_noun(mut self, surface: &str, reading: &str) -> Self {
        let pos = vec!["名詞".to_string(), "固有名詞".to_string()];
        self.words.push((surface.to_string(), reading.to_string(), pos));
        self
    }

    /// 品詞を決めて語を足す（品詞は `,` 区切り。例: `"副詞,*,*,*,*,*"`）。
    pub fn with_word(mut self, surface: &str, reading: &str, pos: &str) -> Self {
        let pos = pos.split(',').map(str::to_string).collect();
        self.words.push((surface.to_string(), reading.to_string(), pos));
        self
    }

    fn longest_match(&self, rest: &[char]) -> Option<&(String, String, Vec<String>)> {
        self.words
            .iter()
            .filter(|(surface, _, _)| {
                let word: Vec<char> = surface.chars().collect();
                rest.starts_with(&word)
            })
            .max_by_key(|(surface, _, _)| surface.chars().count())
    }
}

impl Analyzer for FakeAnalyzer {
    fn tokenize(&self, text: &str) -> Result<Vec<Morpheme>, ReadingError> {
        Ok(self.tokenize_with_oov(text)?.into_iter().map(|(m, _)| m).collect())
    }

    /// 辞書の語に当たらない字は、1字ずつの辞書にない語（読みなし）にする。
    fn tokenize_with_oov(&self, text: &str) -> Result<Vec<(Morpheme, bool)>, ReadingError> {
        let chars: Vec<char> = text.chars().collect();
        let mut morphemes = Vec::new();
        let mut position = 0;
        while position < chars.len() {
            let (surface, reading, pos, unknown) = match self.longest_match(&chars[position..]) {
                Some((surface, reading, pos)) => (surface.clone(), reading.clone(), pos.clone(), false),
                None => (
                    chars[position].to_string(),
                    String::new(),
                    vec!["記号".to_string()],
                    true,
                ),
            };
            let length = surface.chars().count();
            let morpheme = Morpheme {
                surface,
                reading,
                start: position,
                end: position + length,
                pos,
            };
            morphemes.push((morpheme, unknown));
            position += length;
        }
        Ok(morphemes)
    }

    fn reading(&self, text: &str) -> Result<String, ReadingError> {
        Ok(self
            .tokenize(text)?
            .into_iter()
            .map(|m| if m.reading.is_empty() { m.surface } else { m.reading })
            .collect())
    }

    fn dictionary_entries(&self, surface: &str) -> Result<Vec<(String, String)>, ReadingError> {
        if !self.lookup {
            return Ok(Vec::new());
        }
        Ok(self
            .words
            .iter()
            .filter(|(word, _, _)| word == surface)
            .map(|(word, reading, _)| (word.clone(), reading.clone()))
            .collect())
    }
}

/// 出力の文ごとに決めた対数確率を返す zenz。ビーム探索の候補は、プロンプトの読みごとに決める。
#[derive(Default)]
pub struct FakeZenz {
    pub scores: HashMap<String, f64>,
    pub beams: HashMap<String, Vec<(String, f64)>>,
    /// この読みのプロンプトは「長すぎる」ことにする
    pub overflow_readings: Vec<String>,
    pub prompts: RefCell<Vec<String>>,
    /// この読みのプロンプトを受けたら、取り消しの旗を立てる（取り消しの試験用）
    pub cancel_on_reading: Option<(String, &'static AtomicBool)>,
}

const DEFAULT_LOGPROB: f64 = -0.1;

fn prompt_reading(prompt: &str) -> String {
    prompt
        .split(INPUT_TAG)
        .nth(1)
        .and_then(|rest| rest.split(OUTPUT_TAG).next())
        .unwrap_or_default()
        .to_string()
}

impl FakeZenz {
    fn check_overflow(&self, prompt: &str) -> Result<(), ModelError> {
        self.prompts.borrow_mut().push(prompt.to_string());
        if let Some((reading, flag)) = &self.cancel_on_reading {
            if *reading == prompt_reading(prompt) {
                flag.store(true, Ordering::Relaxed);
            }
        }
        if self.overflow_readings.contains(&prompt_reading(prompt)) {
            return Err(ModelError::ContextOverflow {
                tokens: 2000,
                limit: 1024,
            });
        }
        Ok(())
    }
}

impl KanaKanjiModel for FakeZenz {
    fn score_outputs(&mut self, prompt: &str, outputs: &[&str]) -> Result<Vec<f64>, ModelError> {
        self.check_overflow(prompt)?;
        Ok(outputs
            .iter()
            .map(|output| self.scores.get(*output).copied().unwrap_or(DEFAULT_LOGPROB))
            .collect())
    }

    /// 全文ローマ字の段階の変換。空を返す（変換の候補を作らないので、全文ローマ字の段階は何も直さない）。
    fn greedy(
        &mut self,
        prompt: &str,
        _max_new_tokens: usize,
        _cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<String>, ModelError> {
        self.check_overflow(prompt)?;
        Ok(Some(String::new()))
    }

    fn beam(&mut self, prompt: &str, width: usize, _max_new_tokens: usize) -> Result<Vec<(String, f64)>, ModelError> {
        self.check_overflow(prompt)?;
        let mut hypotheses = self.beams.get(&prompt_reading(prompt)).cloned().unwrap_or_default();
        hypotheses.truncate(width);
        Ok(hypotheses)
    }
}

/// 入力の行を関数で書き換える段階2 のモデル。トークン数は文字数とみなす。
pub struct FakeGenerator<F: FnMut(&str) -> String> {
    pub respond: F,
    pub finish: FinishReason,
    pub max_tokens_seen: Vec<usize>,
    pub prompts_seen: Vec<String>,
    /// この回数だけ生成したら、取り消しの旗を立てる（取り消しの試験用）
    pub cancel_after: Option<(usize, &'static AtomicBool)>,
    /// この入力の行は「コンテキストに入らない」ことにする
    pub overflow_inputs: Vec<String>,
    /// 次の1回だけ llama.cpp のエラーを返す（エラーの後の呼び出しが正常かの試験用）
    pub fail_next: bool,
}

impl<F: FnMut(&str) -> String> FakeGenerator<F> {
    pub fn new(respond: F) -> Self {
        Self {
            respond,
            finish: FinishReason::Stop,
            max_tokens_seen: Vec::new(),
            prompts_seen: Vec::new(),
            cancel_after: None,
            overflow_inputs: Vec::new(),
            fail_next: false,
        }
    }
}

fn user_text(prompt: &[PromptPart]) -> String {
    match prompt.get(4) {
        Some(PromptPart::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

impl<F: FnMut(&str) -> String> TextGenerator for FakeGenerator<F> {
    fn count_tokens(&mut self, text: &str) -> Result<usize, ModelError> {
        Ok(text.chars().count())
    }

    fn generate(
        &mut self,
        prompt: &[PromptPart],
        max_tokens: usize,
        cancel: &AtomicBool,
    ) -> Result<Generation, ModelError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Generation {
                text: String::new(),
                finish: FinishReason::Cancelled,
                prompt_tokens: 0,
                completion_tokens: 0,
            });
        }
        if std::mem::take(&mut self.fail_next) {
            return Err(ModelError::Llama {
                operation: "評価",
                message: "偽のエラー".to_string(),
            });
        }
        if self.overflow_inputs.contains(&user_text(prompt)) {
            return Err(ModelError::ContextOverflow {
                tokens: 5000,
                limit: 4096,
            });
        }
        self.max_tokens_seen.push(max_tokens);
        self.prompts_seen.push(render(prompt));
        if let Some((after, flag)) = self.cancel_after {
            if self.max_tokens_seen.len() >= after {
                flag.store(true, Ordering::Relaxed);
            }
        }
        let text = (self.respond)(&user_text(prompt));
        Ok(Generation {
            completion_tokens: text.chars().count(),
            text,
            finish: self.finish,
            prompt_tokens: 7,
        })
    }
}
