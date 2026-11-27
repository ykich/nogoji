"""romaji_fix（Python の参照実装）の、モデルを使わない部分の記録を書き出す。Rust の試験（tests/romaji_golden.rs）が読む。

使い方（eval/ で。形態素解析もモデルも使わない）:
    NOGOJI_EVAL_DIR=<7d23e07 の eval/> uv run python ../crates/nogoji-model/tools/export_romaji_golden.py

参照の実装はコミット b9f04f8 の romaji_candidates.py / romaji_fix.py（7d23e07 に片仮名の規則を足したもの）。
作業中の版で書き出さないよう、そのコミットを取り出して渡す。

書き出すもの: crates/nogoji-model/tests/fixtures/romaji_golden.json
例の文はすべてこの記録のために作ったもの（データセットの文は使わない）。乱数の例は種を固定している。
"""

import json
import os
import random
import sys
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
# nogoji_eval はパッケージとして入っていないので、eval/ から読む。
# 参照するコミットのコードを別の場所に取り出したときは、その eval/ を NOGOJI_EVAL_DIR で渡す
# （例: git archive 7d23e07 eval/nogoji_eval | tar -x -C /tmp/ref && NOGOJI_EVAL_DIR=/tmp/ref/eval ...）
sys.path.insert(0, os.environ.get("NOGOJI_EVAL_DIR", str(REPO_DIR / "eval")))

from nogoji_eval import kana_romaji  # noqa: E402
from nogoji_eval import romaji_candidates as rc  # noqa: E402
from nogoji_eval import romaji_fix as rf  # noqa: E402
from nogoji_eval.typo_inject import ADJACENT_KEYS  # noqa: E402

OUT_PATH = REPO_DIR / "crates" / "nogoji-model" / "tests" / "fixtures" / "romaji_golden.json"
SEED = 20261124
RANDOM_KEYS = 400
RANDOM_KANA = 300
KEY_ALPHABET = "abcdefghijklmnopqrstuvwxyz-"

LATIN_TEXTS = [
    "今日はさmくて眠い。", "資料はDrivenoフォルダにある。", "明日のKPIは良い。", "これは pen です。",
    "詳細は https://example.com/abc で。", "`git`で入れる。", "abcです。", "今日はさｍくて眠い。",
    "資料はＤｒｉｖｅｎｏフォルダ。", "写真はiPadde撮った。", "メモはWordbiある。", "昔はよくkわで遊んだ。",
    "いtも", "でsう", "ABCdefの", "x", "あxいyう", "Slacknoチャンネル",
]
RUNS = ["tmo", "Drivede", "ewDrive", "macde", "Xylophonede", "sushi", "kimono", "ne", "ta", "Slack", "koro",
        "abcdefghij", "aBcDe", "k", "sy", "Wordbi", "ｍ", "ＤｒｉｖｅＸ"]


def neighbour(data):
    return None if data is None else rc.Neighbour(data["start"], data["end"], data["surface"], tuple(data["readings"]),
                                                  data["converted"])


# 隣の語を手で与える窓の例（Python の test_romaji_fix.py と同じ形）
WINDOW_CASES = [
    {"text": "昔はよくkわで遊んだ。", "span": [4, 5],
     "left": {"start": 2, "end": 4, "surface": "よく", "readings": ["よく"], "converted": False},
     "right": {"start": 5, "end": 6, "surface": "わ", "readings": ["わ"], "converted": False}},
    {"text": "昔はよくk輪で遊んだ。", "span": [4, 5],
     "left": {"start": 2, "end": 4, "surface": "よく", "readings": ["よく"], "converted": False},
     "right": {"start": 5, "end": 6, "surface": "輪", "readings": ["わ", "りん"], "converted": True}},
    {"text": "ここkあり。", "span": [2, 3], "left": None,
     "right": {"start": 3, "end": 4, "surface": "あ", "readings": ["あ"], "converted": False}},
    {"text": "資料はDrivenoフォルダにある。", "span": [3, 10], "left": None, "right": None},
    {"text": "今日はさmくて眠い。", "span": [4, 5],
     "left": {"start": 3, "end": 4, "surface": "さ", "readings": ["さ"], "converted": False},
     "right": {"start": 5, "end": 6, "surface": "く", "readings": ["く"], "converted": False}},
    {"text": "彼はかんpじょと来た。", "span": [4, 5],
     "left": {"start": 2, "end": 4, "surface": "かん", "readings": ["かん"], "converted": False},
     "right": {"start": 5, "end": 7, "surface": "じょ", "readings": ["じょ"], "converted": False}},
    {"text": "メモはWordbiある。", "span": [3, 9], "left": None, "right": None},
    {"text": "資料はＤｒｉｖｅｎｏフォルダ。", "span": [3, 10], "left": None, "right": None},
    {"text": "今日はさｍくて眠い。", "span": [4, 5],
     "left": {"start": 3, "end": 4, "surface": "さ", "readings": ["さ"], "converted": False},
     "right": {"start": 5, "end": 6, "surface": "く", "readings": ["く"], "converted": False}},
    {"text": "大きなq道を歩く。", "span": [3, 4],
     "left": {"start": 0, "end": 3, "surface": "大きな", "readings": ["おおきな"], "converted": True},
     "right": {"start": 4, "end": 5, "surface": "道", "readings": ["みち", "どう"], "converted": True}},
    {"text": "いtも", "span": [1, 2],
     "left": {"start": 0, "end": 1, "surface": "い", "readings": ["い"], "converted": False},
     "right": {"start": 2, "end": 3, "surface": "も", "readings": ["も"], "converted": False}},
    {"text": "写真はiPadde撮った。", "span": [3, 8], "left": None,
     "right": {"start": 8, "end": 9, "surface": "撮", "readings": ["と"], "converted": True}},
    # 片仮名の規則（b9f04f8）
    {"text": "新しいパソkンを買う。", "span": [5, 6],
     "left": {"start": 3, "end": 5, "surface": "パソ", "readings": ["ぱそ"], "converted": True},
     "right": {"start": 6, "end": 7, "surface": "ン", "readings": ["ん"], "converted": True}},
    {"text": "ワイfァイを使う。", "span": [2, 3],
     "left": {"start": 0, "end": 2, "surface": "ワイ", "readings": ["わい"], "converted": True},
     "right": {"start": 3, "end": 5, "surface": "ァイ", "readings": ["ぁい"], "converted": True}},
    {"text": "詳細はmールで送る。", "span": [3, 4],
     "left": {"start": 2, "end": 3, "surface": "は", "readings": ["は"], "converted": False},
     "right": {"start": 4, "end": 6, "surface": "ール", "readings": ["ーる"], "converted": True}},
    {"text": "テストsた。", "span": [3, 4],
     "left": {"start": 0, "end": 3, "surface": "テスト", "readings": ["てすと"], "converted": True},
     "right": {"start": 4, "end": 5, "surface": "た", "readings": ["た"], "converted": False}},
    {"text": "カメrで撮る。", "span": [2, 3],
     "left": {"start": 0, "end": 2, "surface": "カメ", "readings": ["かめ"], "converted": True},
     "right": {"start": 3, "end": 4, "surface": "で", "readings": ["で"], "converted": False}},
    {"text": "これはアプr", "span": [5, 6],
     "left": {"start": 3, "end": 5, "surface": "アプ", "readings": ["あぷ"], "converted": True}, "right": None},
    {"text": "サーvスを使う。", "span": [2, 3],
     "left": {"start": 0, "end": 2, "surface": "サー", "readings": ["さー"], "converted": True},
     "right": {"start": 3, "end": 4, "surface": "ス", "readings": ["す"], "converted": True}},
    {"text": "駅mローだ。", "span": [1, 2],
     "left": {"start": 0, "end": 1, "surface": "駅", "readings": ["えき"], "converted": True},
     "right": {"start": 2, "end": 4, "surface": "ロー", "readings": ["ろー"], "converted": True}},
]
# 英字だった部分の文字種（latin_scripts）の例
SCRIPT_CASES = [
    ["パソkンを買う。", [2, 3]], ["mールを送る。", [0, 1]], ["会議室mールで。", [3, 4]], ["「mール」を見て。", [1, 2]],
    ["詳細はmールで。", [3, 4]], ["今日はさmくて。", [4, 5]], ["昔はよくk輪で。", [4, 5]], ["そーkで。", [2, 3]],
    ["コーkで。", [2, 3]], ["ローーkだ。", [3, 4]], ["ーkの", [1, 2]], ["これはアプr", [5, 6]], ["はmールで。", [1, 2]],
    ["はmー。", [1, 2]], ["x", [0, 1]], ["々xア", [1, 2]],
]


def candidate_record(candidate):
    layout = candidate.layout
    head, tail = rc.protected_kana(candidate)
    return {
        "replaced": candidate.replaced, "kana": candidate.kana, "reading": candidate.reading, "cost": candidate.cost,
        "start": layout.start, "end": layout.end, "pre": layout.pre, "core": layout.core, "post": layout.post,
        "reverted": layout.reverted, "head_kept": min(layout.head_kept, 1 << 30),
        "tail_kept": min(layout.tail_kept, 1 << 30), "protected": [head, tail],
    }


def layout_record(layout):
    return {
        "start": layout.start, "end": layout.end, "pre": layout.pre, "core": layout.core, "post": layout.post,
        "pre_focus": list(layout.pre_focus), "post_focus": list(layout.post_focus), "cost": layout.cost,
        "reverted": layout.reverted, "left_kana": layout.left_kana, "left_keys": layout.left_keys,
        "right_kana": layout.right_kana, "right_keys": layout.right_keys, "scripts": list(layout.scripts),
    }


def window_record(case):
    left, right = neighbour(case["left"]), neighbour(case["right"])
    layouts = rc.layouts_for(case["text"], tuple(case["span"]), left, right)
    candidates = rc.gather_candidates(case["text"], layouts, max_distance=1)
    selected, truncated = rf.select_for_scoring(candidates)
    return {
        **case,
        "neighbour_options": [[[o.keys, o.cost, o.kana, o.reverted, o.katakana] for o in rc.neighbour_options(n)]
                              for n in (left, right)],
        "layouts": [layout_record(layout) for layout in layouts],
        "candidates": [candidate_record(c) for c in candidates],
        "selected": [c.replaced for c in selected],
        "truncated": truncated,
    }


def edit_record(keys, lo, hi):
    return {"keys": keys, "lo": lo, "hi": hi,
            "variants": [[new, cost, delta, head, tail] for new, cost, delta, head, tail in rc.edit_variants(keys, lo, hi)]}


def random_keys(rng):
    return "".join(rng.choice(KEY_ALPHABET) for _ in range(rng.randint(0, 9)))


def random_kana(rng):
    units = sorted(kana_romaji.KEY_TABLE) + ["っ", "ん"]
    return "".join(rng.choice(units) for _ in range(rng.randint(0, 6)))


def main():
    rng = random.Random(SEED)
    key_inputs = ["kanji", "nnn", "kka", "tta", "xtu", "shi", "chu", "nya", "n", "kn", "-", "a-i", "qqq", "kro"]
    key_inputs += [random_keys(rng) for _ in range(RANDOM_KEYS)]
    kana_inputs = ["さむい", "ちいさいころ", "かのじょ", "きって", "しゃしん", "こんにちは", "ほんや", "きゃっと", "ゔぁ", "ー"]
    kana_inputs += [random_kana(rng) for _ in range(RANDOM_KANA)]
    record = {
        "ime_table": kana_romaji.IME_TABLE,
        "key_table": kana_romaji.KEY_TABLE,
        "adjacent_keys": ADJACENT_KEYS,
        "ime_convert": [[keys, kana_romaji.ime_convert(keys)] for keys in key_inputs],
        "to_keys": [[kana, kana_romaji.to_keys(kana)] for kana in kana_inputs],
        "latin_spans": [[text, [list(s) for s in rc.find_latin_spans(text)]] for text in LATIN_TEXTS],
        "split_latin_run": [[run, [list(s) for s in rc.split_latin_run(rc.to_ascii_letters(run))]] for run in RUNS],
        "romaji_word": [[run, rc.is_romaji_word(run)] for run in RUNS],
        "edits": [edit_record("sami", 2, 3), edit_record("abcdef", 2, 3), edit_record("nkeo", 0, 3),
                  edit_record("kokorokwa", 6, 8), edit_record("sss", 0, 3)],
        "windows": [window_record(case) for case in WINDOW_CASES],
        "latin_scripts": [[text, span, list(rc.latin_scripts(text, tuple(span)))] for text, span in SCRIPT_CASES],
    }
    OUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUT_PATH.write_text(json.dumps(record, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    print(f"{OUT_PATH}: 窓 {len(WINDOW_CASES)} / 候補 {sum(len(w['candidates']) for w in record['windows'])}")


if __name__ == "__main__":
    main()
