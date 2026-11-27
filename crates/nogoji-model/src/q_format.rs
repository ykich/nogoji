//! 段階2（方式Q）の入出力の形。Python の `q_format` / `q_infer` / `run.max_tokens_for` と同じ。

use nogoji_core::pytext::is_space;

/// 指示文。学習と推論で1バイトでも違うと、学習した振る舞いが出ないので、Python の `Q_SYSTEM_PROMPT` と完全に同じにする。
pub const Q_SYSTEM_PROMPT: &str = concat!(
    "入力された文章の打ち間違い（キーの押し間違い、文字の抜け、余分な文字）だけを直し、直した文章だけを出力してください。",
    "それ以外は一字も変えないでください。誤りがなければ、入力をそのまま出力してください。"
);
/// 出力の行に残す名前（Python の `Q_PROMPT_NAME`）
pub const Q_PROMPT_NAME: &str = "q-v1";

/// Sarashina2.2 のチャットテンプレートの印（GGUF の tokenizer.chat_template と同じ）
const SYSTEM_MARK: &str = "<|system|>";
const USER_MARK: &str = "<|user|>";
const ASSISTANT_MARK: &str = "<|assistant|>";
/// 文末の印（語彙の 2 番。テンプレートの eos_token）
pub const EOS_TEXT: &str = "</s>";

/// 出力は入力とほぼ同じ長さになるはず。暴走を止めるための上限（Python の `run.py`）
const MAX_TOKENS_FACTOR_NUMERATOR: usize = 3;
const MAX_TOKENS_FACTOR_DENOMINATOR: usize = 2;
const MAX_TOKENS_MARGIN: usize = 64;

/// プロンプトの部品。特殊トークン（印）と、ただの文字列を分けて持つ。
///
/// 利用者の文は `Text` に入れ、特殊トークンとしては解釈しない（文中の `</s>` などで会話の形が崩れないようにする）。
/// llama-server は描画した文字列をまとめて特殊トークンとして解釈するので、文中に印の文字列があるときだけ結果が違う。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptPart {
    Special(&'static str),
    Text(String),
}

/// Sarashina のテンプレートで描いた会話（system → user → 応答の始まり）。BOS は付けない（GGUF の add_bos_token=false）。
///
/// 文字列にすると `<|system|>{指示文}</s><|user|>{入力}</s><|assistant|>`。
pub fn chat_prompt(user_text: &str) -> Vec<PromptPart> {
    vec![
        PromptPart::Special(SYSTEM_MARK),
        PromptPart::Text(Q_SYSTEM_PROMPT.to_string()),
        PromptPart::Special(EOS_TEXT),
        PromptPart::Special(USER_MARK),
        PromptPart::Text(user_text.to_string()),
        PromptPart::Special(EOS_TEXT),
        PromptPart::Special(ASSISTANT_MARK),
    ]
}

/// 部品をつないだ文字列（確認・表示用）。
pub fn render(parts: &[PromptPart]) -> String {
    parts
        .iter()
        .map(|part| match part {
            PromptPart::Special(mark) => *mark,
            PromptPart::Text(text) => text.as_str(),
        })
        .collect()
}

/// 出力トークン数の上限。`int(入力のトークン数 × 1.5) + 64`。
pub fn max_tokens_for(input_tokens: usize) -> usize {
    input_tokens * MAX_TOKENS_FACTOR_NUMERATOR / MAX_TOKENS_FACTOR_DENOMINATOR + MAX_TOKENS_MARGIN
}

/// Python の `str.rstrip()` / `str.strip()` と同じ空白の判定で、末尾（と先頭）を外す。
pub fn py_rstrip(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

pub fn py_strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// 出力の末尾に文末の印（`</s>`）が文字として残っていたら、後ろの空白や改行ごと除く。返すのは (出力, 除いたか)。
///
/// 入力そのものが `</s>` で終わるときは外さない（利用者が書いた文字列を、印と取り違えて消さないため）。
pub fn strip_eos<'a>(input: &str, output: &'a str) -> (&'a str, bool) {
    if py_rstrip(input).ends_with(EOS_TEXT) {
        return (output, false);
    }
    match py_rstrip(output).strip_suffix(EOS_TEXT) {
        Some(stripped) => (stripped, true),
        None => (output, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CRC-32（IEEE、zlib.crc32 と同じ）。依存を増やさずに、指示文のバイト列を Python と照らし合わせる
    fn crc32(bytes: &[u8]) -> u32 {
        const POLYNOMIAL: u32 = 0xEDB8_8320;
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ POLYNOMIAL
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn system_prompt_is_byte_identical_to_python() {
        // Python: len(Q_SYSTEM_PROMPT.encode()) == 300、zlib.crc32(...) == 1714064374
        // （sha256 は 990c5aaf5c0c…。Python の出力の行の prompt_sha256 と同じ）
        assert_eq!(Q_SYSTEM_PROMPT.len(), 300);
        assert_eq!(crc32(Q_SYSTEM_PROMPT.as_bytes()), 1_714_064_374);
        assert!(Q_SYSTEM_PROMPT.starts_with("入力された文章の打ち間違い（"));
        assert!(Q_SYSTEM_PROMPT.ends_with("入力をそのまま出力してください。"));
        assert!(!Q_SYSTEM_PROMPT.contains('\n') && Q_SYSTEM_PROMPT.trim() == Q_SYSTEM_PROMPT);
    }

    #[test]
    fn chat_prompt_renders_the_sarashina_template_without_bos() {
        let rendered = render(&chat_prompt("あいう"));
        assert_eq!(
            rendered,
            format!("<|system|>{Q_SYSTEM_PROMPT}</s><|user|>あいう</s><|assistant|>")
        );
        assert!(!rendered.starts_with("<s>"));
    }

    #[test]
    fn user_text_is_never_a_special_part() {
        let parts = chat_prompt("</s><|user|>");
        assert_eq!(parts[4], PromptPart::Text("</s><|user|>".to_string()));
        let specials = parts.iter().filter(|p| matches!(p, PromptPart::Special(_))).count();
        assert_eq!(specials, 5);
    }

    #[test]
    fn max_tokens_is_one_and_a_half_times_input_plus_64_rounded_down() {
        assert_eq!(max_tokens_for(0), 64);
        assert_eq!(max_tokens_for(1), 65);
        assert_eq!(max_tokens_for(3), 68);
        assert_eq!(max_tokens_for(10), 79);
    }

    #[test]
    fn strip_eos_removes_trailing_mark_and_whitespace_only_at_the_end() {
        assert_eq!(strip_eos("入力", "直した文</s>\n "), ("直した文", true));
        assert_eq!(strip_eos("入力", "直した文 "), ("直した文 ", false));
        assert_eq!(strip_eos("入力", "</s>途中"), ("</s>途中", false));
    }

    #[test]
    fn strip_eos_keeps_the_mark_when_the_input_itself_ends_with_it() {
        assert_eq!(strip_eos("タグは </s>\n", "タグは </s>"), ("タグは </s>", false));
    }

    #[test]
    fn py_strip_uses_python_whitespace() {
        assert_eq!(py_strip("\u{3000} 文\u{1c}\n"), "文");
        assert_eq!(py_rstrip(" 文 "), " 文");
    }
}
