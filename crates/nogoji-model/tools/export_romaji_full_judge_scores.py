"""判定役の採点（romaji_full_judge.SarashinaScorer）の点数を、手で作った行について書き出す。
Rust の試験（tests/judge_scores.rs。#[ignore]、モデルが要る）が、同じ行の Rust の点数と比べる。

使い方（eval/ で。方式Q の GGUF が要る）:
    uv run --group zenz python ../crates/nogoji-model/tools/export_romaji_full_judge_scores.py

書き出すもの: crates/nogoji-model/tests/fixtures/romaji_full_judge_scores.json
log_prob_padded は、行の後ろに EOS を足して PADDED_TOKENS トークンにしてから評価した点数（Rust の採点と同じ形。
後ろに足した印は前の位置の logits を変えないが、短いバッチは llama.cpp の計算の道筋が変わり、値が 1e-2 程度動く）。
行はこの記録のために作ったもの（データセットの文は使わない）。BOS・EOS の番号とトークン数も残す
（数値の違いと、トークン化の違いを見分けるため）。採点できない行（空・長すぎる）は error に理由を残す。
"""

import json
import os
import sys
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
EVAL_DIR = Path(os.environ.get("NOGOJI_EVAL_DIR", str(REPO_DIR / "eval")))
sys.path.insert(0, str(EVAL_DIR))

import numpy as np  # noqa: E402

from nogoji_eval.romaji_full_judge import DEFAULT_MODEL_PATH, SarashinaScorer  # noqa: E402

OUT_PATH = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / "romaji_full_judge_scores.json"
# 1回の評価（Rust の SCORE_BATCH = 128 トークン）に収まらない行と、コンテキスト（512）に収まらない行
LONG_LINE = "これは長い行の試験です。" * 30
LONGER_LINE = "明日は晴れるでしょう。" * 70
TOO_LONG_LINE = "長い" * 600
# 語彙でいちばん長いトークン（24 バイト）の1つだけでできた行。Rust の採点はバイト数が 512 × 32 を超える行を
# トークンにせずに「長すぎる」にする（score.rs の MAX_SCORE_LINE_BYTES）。その手前の 12000 バイト（500 トークン）は
# どちらも採点でき、超えた 16392 バイト（683 トークン）はどちらも長すぎる
LONGEST_TOKEN = "思ったんですけど"
DENSE_LINE = LONGEST_TOKEN * 500
DENSE_TOO_LONG_LINE = LONGEST_TOKEN * 683
# Rust の採点（llama/sarashina/score.rs の MIN_SCORE_TOKENS）と同じ、一度に評価する最小のトークン数
PADDED_TOKENS = 32
LINES = [
    "今日は雨です。", "kyouha ame desu.", "I made some tea.", "Iまで染めてあ。", "haha same", "母さめ",
    "no worries mate", "node --version", "Chromemo Safari mo ugokanai", "ChromeもSafariも動かない",
    "GitHubでissueを立てた。", "githubdeissuewotateta", "明日の会議は十時からです。",
    "ashita no kaigi ha juuji kara desu.", "cargo build --release", "npm run build", "それは良いアイデアですね！",
    "Let's meet at the station.", "駅で会いましょう。", "ekide aimashou", "　全角の空白で始まる行",
    "😀 絵文字を含む行", "Tokyo to Osaka", "Tokyo と Osaka", "a", "、", "<s> special token text </s>",
    "Next.jsで作ったアプリ", " 前後に空白 ", LONG_LINE, LONGER_LINE, TOO_LONG_LINE, "",
    DENSE_LINE, DENSE_TOO_LONG_LINE,
]


def padded_log_prob(llm, line):
    """行の後ろに EOS を足して PADDED_TOKENS トークンにしてから評価した、行のトークンの対数確率の合計。"""
    tokens = llm.tokenize(line.encode("utf-8"), add_bos=False, special=False)
    every = [llm.token_bos()] + tokens + [llm.token_eos()]
    llm.reset()
    llm.eval(every + [llm.token_eos()] * max(0, PADDED_TOKENS - len(every)))
    picked = []
    for i, target in enumerate(every[1:]):
        row = np.asarray(llm.scores[i], dtype=np.float64)
        picked.append(float(row[target] - np.logaddexp.reduce(row)))
    return sum(picked[:-1])


def main():
    scorer = SarashinaScorer(DEFAULT_MODEL_PATH)
    llm = scorer._llm  # noqa: SLF001  BOS・EOS の番号を残すため
    rows = []
    for line in LINES:
        row = {"line": line}
        try:
            score = scorer.score(line)
            row.update({"log_prob": score.log_prob, "end_log_prob": score.end_log_prob, "tokens": score.tokens,
                        "chars": score.chars, "log_prob_padded": padded_log_prob(llm, line)})
        except Exception as error:  # noqa: BLE001  採点できない行（空・長すぎる）は理由を残す
            row["error"] = type(error).__name__
        rows.append(row)
    record = {"model": DEFAULT_MODEL_PATH.name, "bos": llm.token_bos(), "eos": llm.token_eos(), "rows": rows}
    OUT_PATH.write_text(json.dumps(record, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    print(f"{OUT_PATH}: {len(rows)} 行（採点できない行 {sum('error' in r for r in rows)}）")


if __name__ == "__main__":
    main()
