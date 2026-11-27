"""全文ローマ字の段階が Sudachi に頼る2つの判定（Python の SudachiWords と SudachiReader）の記録を書き出す。
Rust の試験（tests/romaji_full_sudachi.rs。辞書があるときだけ動く）が読む。

使い方（eval/ で。SudachiPy と辞書を使う。モデルは使わない）:
    uv run --group zenz python ../crates/nogoji-model/tools/export_romaji_full_sudachi.py

入力は、tools/export_romaji_full_golden.py の記録（romaji_full_golden.json）の文と候補から作る（データセットの文は使わない）。
書き出すもの: crates/nogoji-model/tests/fixtures/romaji_full_sudachi.json

ライセンス: 書き出す記録には SudachiDict（sudachidict_core、Apache License 2.0、
https://github.com/WorksApplications/SudachiDict）から引いた語と読みが入る。配布するときは表記を残す。
"""

import json
import os
import re
import sys
from importlib.metadata import version
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
sys.path.insert(0, os.environ.get("NOGOJI_EVAL_DIR", str(REPO_DIR / "eval")))

from nogoji_eval.english_words import load_table  # noqa: E402
from nogoji_eval.romaji_full import SudachiReader, SudachiWords  # noqa: E402
from nogoji_eval.romaji_full_segment import ENGLISH_FUNCTION_WORDS  # noqa: E402

FIXTURES = REPO_DIR / "crates" / "nogoji-model" / "tests" / "fixtures"
GOLDEN_PATH = FIXTURES / "romaji_full_golden.json"
OUT_PATH = FIXTURES / "romaji_full_sudachi.json"
MIN_CHARS = 3
MAX_CHARS = 12
EXTRA_WORDS = ["demo", "memo", "cafe", "docker", "made", "site", "thanks", "update", "review", "merge", "branch",
               "think", "please", "open", "send", "resend", "plausible", "llama", "vercel", "hono", "bun", "kakunin"]


def substrings(word):
    return {word[a:b] for a in range(len(word)) for b in range(a + MIN_CHARS, min(len(word), a + MAX_CHARS) + 1)}


def main():
    golden = json.loads(GOLDEN_PATH.read_text(encoding="utf-8"))
    sources = [case["source"] for case in golden["fix"]]
    words = set(load_table()) | set(ENGLISH_FUNCTION_WORDS) | set(EXTRA_WORDS)
    for source in sources:
        # 英字の並びごと（記号の名前・ファイル名のあとの続きや、大文字の語がくっついた語の一部も引くので、記号で区切る）
        for token in re.findall("[A-Za-z]+", source):
            words |= substrings(token.lower())
    words = sorted(w for w in words if len(w) < 40)
    outputs = sorted({o["text"] for case in golden["fix"] for r in case["records"] for o in r["options"]}
                     | {case["output"] for case in golden["fix"]})
    extra_word, reader = SudachiWords(), SudachiReader()
    record = {
        "sudachipy": version("sudachipy"), "sudachidict_core": version("sudachidict-core"),
        "words": [[w, extra_word(w)] for w in words],
        "readings": [[t, reader(t)] for t in outputs if len(t.encode("utf-8")) < 40000],
    }
    OUT_PATH.write_text(json.dumps(record, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    print(f"{OUT_PATH}: 語 {len(record['words'])}（辞書にある {sum(v for _, v in record['words'])}）/ 読み {len(record['readings'])}")


if __name__ == "__main__":
    main()
