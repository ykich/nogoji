"""SudachiPy の形態素（表層・読み・文字位置・品詞）を記録する。tests/sudachi_morphemes.rs が sudachi.rs と比べる。

使い方（eval/ で。SudachiPy が要るので --group zenz）:
    uv run --group zenz python ../crates/nogoji-core/tools/export_morphemes.py

書き出すもの:
    crates/nogoji-core/tests/fixtures/morphemes.json  手書きの文と乱数の文（コミットしてよい）
    data/golden/morphemes.json                        dev のデータセットの文（非公開の評価用データを含むのでコミットしない）

文字位置は Python の str の添字（Unicode スカラー値）。SudachiPy の begin() / end() がそのまま入る。
"""

import json
import random
import sys
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO_DIR / "eval"))  # nogoji_eval はパッケージとして入っていないので、eval/ から読む

from nogoji_eval.export_golden import random_text  # noqa: E402
from nogoji_eval.zenz_reading import Analyzer  # noqa: E402

PUBLIC_PATH = REPO_DIR / "crates" / "nogoji-core" / "tests" / "fixtures" / "morphemes.json"
PRIVATE_PATH = REPO_DIR / "data" / "golden" / "morphemes.json"
LOOKUP_PATH = REPO_DIR / "crates" / "nogoji-core" / "tests" / "fixtures" / "lookups.json"
# 辞書を引く語（手書き）。romaji 段階が、隣の漢字語の別の読みを引くのに使う
LOOKUP_SURFACES = (
    "輪", "道", "大きな", "撮", "日本", "行", "上手", "今日", "東京", "生", "方", "角", "中", "京都", "飛行機",
    "ＡＢＣ", "ﾃｽﾄ", "かな", "カナ", "存在しない語ぽ", "頃", "路", "字",
)
DEV_DATASETS = (
    "eval/datasets/typo_typical_dev.jsonl",
    "eval/datasets/ime_typical_dev.jsonl",
    "eval/datasets/clean_chat.jsonl",
    "eval/datasets/long_injected.jsonl",
)
SEED = 20261123
RANDOM_COUNT = 400
# この記録のために作った文。固有名詞・数字・英字・記号・絵文字・拡張B の漢字・改行・空白・長音を混ぜる
HANDWRITTEN = (
    "",
    "今日は良い天気です。",
    "東京駅から新宿まで、山手線で行きました。",
    "田中さんは2026年11月23日に3.5kmを走った。",
    "ＡＰＩのレスポンスが遅いので、`fetch()` を見直す。",
    "詳しくは https://example.com/docs/ja を見てください。",
    "😀絵文字のあとの文字位置を確かめる😀。",
    "𠮷野家で牛丼を食べた。",
    "コーヒーとケーキ、ヶ月、々。",
    "行頭の空白\n  二行目は字下げ\r\n三行目\t終わり",
    "半角ｶﾀｶﾅと全角カタカナ、①②③。",
    "「括弧」『二重』（丸）【隅付き】",
    "ご意見があれば、今週中に返信してください。",
    "追い返されたので、使い方を読み直した。",
    "　全角空白で始まる文　",
)


def morphemes(analyzer: Analyzer, text: str) -> list[list]:
    return [[m.surface, m.reading, m.start, m.end, list(m.pos)] for m in analyzer.tokenize(text)]


def record(analyzer: Analyzer, texts: list[str]) -> list[dict]:
    unique = list(dict.fromkeys(texts))
    return [{"text": text, "morphemes": morphemes(analyzer, text)} for text in unique]


def dev_sources() -> list[str]:
    texts = []
    for name in DEV_DATASETS:
        with (REPO_DIR / name).open(encoding="utf-8") as f:
            texts += [json.loads(line)["source"] for line in f if line.strip()]
    return texts


def write(path: Path, rows: list[dict]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(rows, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    print(f"{path}: {len(rows)} 文")


def lookups() -> list[dict]:
    from sudachipy import dictionary

    dic = dictionary.Dictionary()
    return [
        {"surface": surface, "entries": [[m.surface(), m.reading_form()] for m in dic.lookup(surface)]}
        for surface in LOOKUP_SURFACES
    ]


def main() -> None:
    write(LOOKUP_PATH, lookups())
    analyzer = Analyzer()
    rng = random.Random(SEED)
    public = list(HANDWRITTEN) + [random_text(rng) for _ in range(RANDOM_COUNT)]
    write(PUBLIC_PATH, record(analyzer, public))
    write(PRIVATE_PATH, record(analyzer, dev_sources()))


if __name__ == "__main__":
    main()
