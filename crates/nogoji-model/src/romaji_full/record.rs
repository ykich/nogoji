//! 並びごとの記録。Python の `RomajiFullFixer.fix` が返す記録（dict）と同じ鍵・同じ値にする。
//!
//! Python で鍵がない場合（`segmentations` など）は `None` にし、JSON にも書かない。`chosen`・`best`・`margin` は
//! 値がなくても `null` で書く（Python と同じ）。

use nogoji_core::Span;
use serde::Serialize;

use super::judge::JudgeRecord;

/// 記録の `options` の1つ（点数の高い順）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionRecord {
    pub text: String,
    /// 言語モデルの点数（小数点以下3桁）
    pub lm: f64,
    /// 仮名にした表の語の数
    pub table: usize,
    /// 表の語のほかの罰（Sudachi の英単語・読みの違い）
    pub extra: f64,
}

/// 並び1つの記録。位置は元の文の文字の番号（消す空白と句読点は含めない）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunRecord {
    pub run: String,
    /// 置き換えた文字列（直さなかったら `None`）
    pub chosen: Option<String>,
    /// 余裕のいちばん大きい候補（閾値に届かなくても入る）
    pub best: Option<String>,
    /// 余裕（小数点以下3桁）
    pub margin: Option<f64>,
    /// 一緒に消す、前後の半角空白の数
    pub absorb: [usize; 2],
    /// 並びの後ろの "," "." を置き換える「、」「。」（置き換えなければ空）
    pub punct: String,
    /// 並びの手前の "," を置き換える「、」
    pub punct_before: String,
    pub options: Vec<OptionRecord>,
    /// 大文字の語がくっついた語から来た並びか（閾値の下限 `MULTI_CAPS_MIN_MARGIN`。`materialize` も同じ下限を使う）
    pub multi_caps: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segmentations: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usable: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invalid_conversions: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_conversions: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading_mismatches: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_lm: Option<f64>,
    /// 直さなかった理由（too-long・english-phrase・unparseable・english-only・no-valid-conversion・overflow: …・
    /// english-context）。候補を比べて閾値に届かなかっただけなら `None`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub latency_ms: u64,
    pub orig_start: usize,
    pub orig_end: usize,
    /// 元の文の行の番号（0 から）
    pub line: usize,
    /// 並びの直前の記号の名前の正しい表記（並びを直すときだけ名前に当てる。なければ空）。後に回した並びにはない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub respell: Option<String>,
    /// 英語の行の短い語の守りで、後に回した並び
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard: Option<bool>,
    /// 判定役の結果（判定役を通した当てた並びだけ。Python の記録の judge と同じ鍵）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judge: Option<JudgeRecord>,
}

impl RunRecord {
    /// 並び `run` の、何も決めていない記録（試験で記録を組み立てるときにも使う）。
    pub fn new(run: String) -> Self {
        Self {
            run,
            chosen: None,
            best: None,
            margin: None,
            absorb: [0, 0],
            punct: String::new(),
            punct_before: String::new(),
            options: Vec::new(),
            multi_caps: false,
            segmentations: None,
            usable: None,
            invalid_conversions: None,
            duplicate_conversions: None,
            reading_mismatches: None,
            original_lm: None,
            reason: None,
            latency_ms: 0,
            orig_start: 0,
            orig_end: 0,
            line: 0,
            respell: None,
            guard: None,
            judge: None,
        }
    }

    pub(crate) fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
}

/// 置き換えで名前に当てた表記の字数（`spacing::respelled_name` と同じ条件。`fix` の記録の respell は、並びの直前に
/// 打ち方どおりの名前があるときだけ入る）。
fn applied_respell(record: &RunRecord) -> usize {
    match record.respell.as_deref() {
        Some(respell) if record.absorb[0] == 0 && record.punct_before.is_empty() => respell.chars().count(),
        _ => 0,
    }
}

/// 全文ローマ字の段階の出力。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RomajiFullOutput {
    /// 直した文
    pub text: String,
    /// 並びごとの記録（元の文での位置の順）
    pub records: Vec<RunRecord>,
}

impl RomajiFullOutput {
    /// 直した並びの数。
    pub fn converted_runs(&self) -> usize {
        self.records.iter().filter(|r| r.chosen.is_some()).count()
    }

    /// 直した並びの、出力の文（`text`）の中での範囲（位置の順）。消した空白と、置き換えた句読点を含む。
    /// 並びの直前の記号の名前を正しい表記にしたとき（respell）は、その名前も範囲に含める（段階2 から守る）。
    ///
    /// 記録の位置は元の文のものなので、前の置き換えの長さの差だけずらす。置き換えどうしは重ならない
    /// （"," を後ろの句読点として置き換えたら、次の並びの手前の句読点にはならない）。
    pub fn output_windows(&self) -> Vec<Span> {
        let mut shift: isize = 0;
        let mut windows = Vec::new();
        for record in &self.records {
            let Some(chosen) = &record.chosen else {
                continue;
            };
            let before = record.punct_before.chars().count() + applied_respell(record);
            let from = record.orig_start.saturating_sub(record.absorb[0] + before);
            let to = record.orig_end + record.absorb[1] + record.punct.chars().count();
            let length = before + chosen.chars().count() + record.punct.chars().count();
            let start = from.saturating_add_signed(shift);
            windows.push(Span::new(start, start + length));
            shift += length as isize - (to - from) as isize;
        }
        windows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(run: &str, chosen: &str, (start, end): (usize, usize), respell: Option<&str>) -> RunRecord {
        RunRecord {
            chosen: Some(chosen.to_string()),
            best: Some(chosen.to_string()),
            orig_start: start,
            orig_end: end,
            respell: respell.map(str::to_string),
            ..RunRecord::new(run.to_string())
        }
    }

    #[test]
    fn output_windows_include_the_respelled_name() {
        // "next.jsde tsukutta" → "Next.jsで作った"（並びは 7 字目から）
        let output = RomajiFullOutput {
            text: "Next.jsで作った".to_string(),
            records: vec![converted("de tsukutta", "で作った", (7, 18), Some("Next.js"))],
        };
        assert_eq!(output.output_windows(), [Span::new(0, 11)]);
        // 表記を当てない記録（respell が空）は名前を含めない
        let plain = RomajiFullOutput {
            text: "next.jsで作った".to_string(),
            records: vec![converted("de tsukutta", "で作った", (7, 18), Some(""))],
        };
        assert_eq!(plain.output_windows(), [Span::new(7, 11)]);
    }
}
