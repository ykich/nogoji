//! 打ち間違いの見つけ方（Python の試作 `detect.py` の厳しいほう（`loose=False`）の `katakana_proposals` /
//! `particle_proposals`）。
//!
//! - 片仮名の語: 辞書にない片仮名の語（2〜12字）を、候補の片仮名に替えると辞書の名詞1語になり、文の未知語が減る
//! - 助詞: 名詞の後ろの、仮名1〜2字の怪しい語（未知語・名詞・動詞など）の位置の仮名1〜3字を、候補の仮名に替えると
//!   格助詞・係助詞・副助詞（`TARGET_PARTICLES`）になる
//!
//! 位置はすべて、渡した文の文字の番号。取り消しは、怪しい語ごと・助詞の窓ごとに確かめる。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use nogoji_core::ReadingError;
use serde::Serialize;

use super::candidates::{candidates, Cause};
use super::ime::{is_hiragana, is_katakana, to_hiragana, to_katakana};
use crate::stage1::Analyzer;

/// 直す所の種類（Python の試作と同じ名前）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProposalKind {
    KatakanaWord,
    Particle,
}

/// 見つけた打ち間違い1つと、直した形（位置は渡した文の文字の番号）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub kind: ProposalKind,
    pub start: usize,
    pub end: usize,
    pub orig: String,
    pub cand: String,
    pub cause: Cause,
}

/// 直した結果が、どれか1つであるべき助詞（Python の `TARGET_PARTICLES`）
const TARGET_PARTICLES: [&str; 16] = [
    "は", "が", "を", "に", "へ", "で", "と", "も", "の", "や", "から", "まで", "より", "など", "だけ", "しか",
];
/// 直した結果の助詞の品詞の2つ目（Python の `CASE_POS`）
const CASE_POS: [&str; 3] = ["格助詞", "係助詞", "副助詞"];
/// 文の途中なら怪しい助動詞（Python の `ODD_AUX`）
const ODD_AUX: [&str; 3] = ["た", "ぬ", "ず"];
/// 怪しい語とみなす品詞の1つ目（Python の `_odd` の一覧）
const ODD_POS: [&str; 6] = ["名詞", "感動詞", "動詞", "副詞", "補助記号", "代名詞"];
/// 見る片仮名の語の長さの上限（Python の `MAX_KATA`）
const MAX_KATAKANA: usize = 12;
/// 助詞の位置で替える仮名の長さの上限（Python の `MAX_WIN`）
const MAX_WINDOW: usize = 3;

/// 形態素1つ（Python の試作の `analyze` の組と同じ中身。位置は文字の番号）。
#[derive(Debug, Clone)]
struct Token {
    surface: Vec<char>,
    begin: usize,
    end: usize,
    pos0: String,
    pos1: String,
    oov: bool,
    dictionary_form: String,
}

/// 見つけるのをやめた理由。
#[derive(Debug)]
pub(crate) enum DetectError {
    /// 取り消しの旗が立っていた
    Cancelled,
    /// 解析器が辞書形を求められない（`Analyzer::tokenize_detailed` が `None`）
    NotImplemented,
    /// 形態素解析に失敗した
    Analysis(ReadingError),
}

impl From<ReadingError> for DetectError {
    fn from(error: ReadingError) -> Self {
        DetectError::Analysis(error)
    }
}

/// 解析の結果を文ごとに覚えておく（Python の `lru_cache` と同じく、同じ文は1回だけ解析する）。
pub(crate) struct Tokens<'a, A: Analyzer + ?Sized> {
    analyzer: &'a A,
    cancel: &'a AtomicBool,
    cache: HashMap<String, Rc<Vec<Token>>>,
}

impl<'a, A: Analyzer + ?Sized> Tokens<'a, A> {
    pub(crate) fn new(analyzer: &'a A, cancel: &'a AtomicBool) -> Self {
        Self {
            analyzer,
            cancel,
            cache: HashMap::new(),
        }
    }

    pub(crate) fn check_cancel(&self) -> Result<(), DetectError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(DetectError::Cancelled);
        }
        Ok(())
    }

    fn analyze(&mut self, text: &str) -> Result<Rc<Vec<Token>>, DetectError> {
        if let Some(tokens) = self.cache.get(text) {
            return Ok(Rc::clone(tokens));
        }
        let tokens: Vec<Token> = self
            .analyzer
            .tokenize_detailed(text)?
            .ok_or(DetectError::NotImplemented)?
            .into_iter()
            .map(|detailed| {
                let mut pos = detailed.morpheme.pos.into_iter();
                Token {
                    surface: detailed.morpheme.surface.chars().collect(),
                    begin: detailed.morpheme.start,
                    end: detailed.morpheme.end,
                    pos0: pos.next().unwrap_or_default(),
                    pos1: pos.next().unwrap_or_default(),
                    oov: detailed.oov,
                    dictionary_form: detailed.dictionary_form,
                }
            })
            .collect();
        let tokens = Rc::new(tokens);
        self.cache.insert(text.to_string(), Rc::clone(&tokens));
        Ok(tokens)
    }

    fn oov_count(&mut self, text: &str) -> Result<usize, DetectError> {
        Ok(self.analyze(text)?.iter().filter(|token| token.oov).count())
    }

    /// 片仮名の候補の語が、辞書の名詞1語か（Python の `word_ok`。厳しいほう）。
    fn word_ok(&mut self, word: &str) -> Result<bool, DetectError> {
        let tokens = self.analyze(word)?;
        let all_known_nouns = tokens.iter().all(|token| !token.oov && token.pos0 == "名詞");
        Ok(all_known_nouns && tokens.len() == 1)
    }
}

/// `chars` の [start, end) を `replacement` に替えた文。
fn replaced(chars: &[char], start: usize, end: usize, replacement: &str) -> String {
    let mut text: String = chars[..start].iter().collect();
    text.push_str(replacement);
    text.extend(&chars[end..]);
    text
}

/// 文 `text` の打ち間違いの候補（Python の `proposals`。片仮名の語をすべて、その後に助詞をすべて）。
pub(crate) fn proposals<A: Analyzer + ?Sized>(
    tokens: &mut Tokens<'_, A>,
    text: &str,
) -> Result<Vec<Proposal>, DetectError> {
    let mut found = katakana_proposals(tokens, text)?;
    found.extend(particle_proposals(tokens, text)?);
    Ok(found)
}

/// 辞書にない片仮名の語の打ち間違い（Python の `katakana_proposals`）。
fn katakana_proposals<A: Analyzer + ?Sized>(
    tokens: &mut Tokens<'_, A>,
    text: &str,
) -> Result<Vec<Proposal>, DetectError> {
    let chars: Vec<char> = text.chars().collect();
    let analyzed = tokens.analyze(text)?;
    let oov_before = tokens.oov_count(text)?;
    let mut found = Vec::new();
    for token in analyzed.iter() {
        let length = token.surface.len();
        if !token.oov || !(2..=MAX_KATAKANA).contains(&length) || !token.surface.iter().all(|&c| is_katakana(c)) {
            continue;
        }
        tokens.check_cancel()?;
        let orig: String = token.surface.iter().collect();
        for (hira, cause) in candidates(&to_hiragana(&orig)) {
            let cand = to_katakana(&hira);
            if !tokens.word_ok(&cand)? {
                continue;
            }
            let new = replaced(&chars, token.begin, token.end, &cand);
            if tokens.oov_count(&new)? >= oov_before {
                continue;
            }
            found.push(Proposal {
                kind: ProposalKind::KatakanaWord,
                start: token.begin,
                end: token.end,
                orig: orig.clone(),
                cand,
                cause,
            });
        }
    }
    Ok(found)
}

/// 名詞の後ろの、仮名1〜2字の怪しい語か（Python の `_odd`。厳しいほう）。怪しい理由があれば `true`。
fn is_odd(tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    let surface = &token.surface;
    if surface.is_empty() || !surface.iter().all(|&c| is_hiragana(c)) || surface.len() > 2 {
        return false;
    }
    let previous = &tokens[index - 1];
    let Some(&last) = previous.surface.last() else {
        return false;
    };
    if !matches!(previous.pos0.as_str(), "名詞" | "代名詞") || is_hiragana(last) || last.is_ascii() {
        return false;
    }
    let next_is_end = tokens.get(index + 1).map_or(true, |next| next.pos0 == "補助記号");
    if token.oov {
        return true;
    }
    let pos0 = token.pos0.as_str();
    if pos0 == "動詞" && matches!(token.dictionary_form.as_str(), "する" | "為る") {
        return false;
    }
    if pos0 == "動詞" && surface.len() > 1 {
        return false;
    }
    if ODD_POS.contains(&pos0) {
        return true;
    }
    if pos0 == "助詞" && token.pos1 == "終助詞" && !next_is_end {
        return true;
    }
    let text: String = surface.iter().collect();
    pos0 == "助動詞" && ODD_AUX.contains(&text.as_str()) && !next_is_end
}

/// 名詞の後ろの、助詞の打ち間違い（Python の `particle_proposals`）。
fn particle_proposals<A: Analyzer + ?Sized>(
    tokens: &mut Tokens<'_, A>,
    text: &str,
) -> Result<Vec<Proposal>, DetectError> {
    let chars: Vec<char> = text.chars().collect();
    let analyzed = tokens.analyze(text)?;
    let oov_before = tokens.oov_count(text)?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut found = Vec::new();
    for index in 1..analyzed.len() {
        if !is_odd(&analyzed, index) {
            continue;
        }
        let begin = analyzed[index].begin;
        for length in 1..=MAX_WINDOW {
            let Some(window) = chars.get(begin..begin + length) else {
                break;
            };
            if !window.iter().all(|&c| is_hiragana(c)) {
                break;
            }
            tokens.check_cancel()?;
            let orig: String = window.iter().collect();
            for (cand, cause) in candidates(&orig) {
                let site = Site {
                    begin,
                    length,
                    oov_before,
                };
                if let Some(proposal) = particle_at(tokens, &chars, &site, cand, cause, &mut seen)? {
                    found.push(proposal);
                }
            }
        }
    }
    Ok(found)
}

/// 助詞の位置（替える仮名の始まり・長さと、元の文の未知語の数）。
struct Site {
    begin: usize,
    length: usize,
    oov_before: usize,
}

/// 窓の仮名を `cand` に替えた文が、名詞の後ろの助詞として成り立てば、その直す所。
fn particle_at<A: Analyzer + ?Sized>(
    tokens: &mut Tokens<'_, A>,
    chars: &[char],
    site: &Site,
    cand: String,
    cause: Cause,
    seen: &mut HashSet<String>,
) -> Result<Option<Proposal>, DetectError> {
    let cand_length = cand.chars().count();
    if cand.contains(['ー', 'っ']) || cand_length > site.length || cause == Cause::VoicingSmallKana {
        return Ok(None);
    }
    let (begin, end) = (site.begin, site.begin + site.length);
    let new = replaced(chars, begin, end, &cand);
    // 同じ文は1回だけ見る（成り立たなかった文も、ほかの窓・ほかの語の位置で見ない。Python と同じ）
    if !seen.insert(new.clone()) {
        return Ok(None);
    }
    let analyzed = tokens.analyze(&new)?;
    let Some(index) = analyzed
        .iter()
        .position(|token| token.begin == begin)
        .filter(|&index| index > 0)
    else {
        return Ok(None);
    };
    if !is_particle_inside(&analyzed, index, begin + cand_length) {
        return Ok(None);
    }
    if tokens.oov_count(&new)? > site.oov_before || is_odd(&analyzed, index) {
        return Ok(None);
    }
    Ok(Some(Proposal {
        kind: ProposalKind::Particle,
        start: begin,
        end,
        orig: chars[begin..end].iter().collect(),
        cand,
        cause,
    }))
}

/// `index` の語が、直した窓（`window_end` まで）の中に収まる、目当ての助詞か。窓に残った字は、次の語（未知語でない
/// 2字以上）にくっついていなければならない。
fn is_particle_inside(tokens: &[Token], index: usize, window_end: usize) -> bool {
    let token = &tokens[index];
    let surface: String = token.surface.iter().collect();
    if token.pos0 != "助詞" || !CASE_POS.contains(&token.pos1.as_str()) || !TARGET_PARTICLES.contains(&surface.as_str())
    {
        return false;
    }
    if token.end > window_end {
        return false;
    }
    if token.end < window_end {
        let Some(next) = tokens.get(index + 1) else {
            return false;
        };
        if next.end <= window_end || next.oov || next.surface.len() < 2 {
            return false;
        }
    }
    true
}
