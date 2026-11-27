"""全文ローマ字の段階の判定役（romaji_full_judge.judge_records）の、Python の参照実装の記録を書き出す。
Rust の試験（tests/romaji_full_judge_golden.rs）が読む。

使い方（eval/ で。モデルは使わない。採点は文字から決まる作り物 fake_score。Rust の試験にも同じ式がある）:
    uv run python ../crates/nogoji-model/tools/export_romaji_full_judge_golden.py

入力の記録:
- tests/fixtures/romaji_full_golden.json の fix・user_fix の例（Python の fix() の記録。文は試験の文字列と手書きと
  種を固定した乱数のもの。データセットの文は使わない）。記録は鍵と番号で指す（この記録には写さない）
- この記録のために手で作った記録（SYNTHETIC。eval/tests/test_romaji_full_judge.py の例と同じ形）。
  上限（契約 9 の字数・契約 10 の呼び出しの数）に届く例は LIMIT_CASES

決まりは既定（delta 2・合計・leave-one-out）。一部の例は別の決まり（isolated・delta 0・1トークンあたり）でも通す。
書き出すもの: crates/nogoji-model/tests/fixtures/romaji_full_judge_golden.json
"""

import json
import os
import sys
from collections import Counter
from pathlib import Path

REPO_DIR = Path(__file__).resolve().parents[3]
EVAL_DIR = Path(os.environ.get("NOGOJI_EVAL_DIR", str(REPO_DIR / "eval")))
sys.path.insert(0, str(EVAL_DIR))

from nogoji_eval.romaji_full_judge import (  # noqa: E402
    MAX_JUDGE_CALLS, MAX_JUDGE_CHARS, MODE_ISOLATED, MODE_LEAVE_ONE_OUT, NORM_TOKEN, NORM_TOTAL, JudgeRule, LineScore,
    apply_records, judge_records,
)

FIXTURES = Path(__file__).resolve().parents[1] / "tests" / "fixtures"
FIX_GOLDEN = FIXTURES / "romaji_full_golden.json"
OUT_PATH = FIXTURES / "romaji_full_judge_golden.json"
# 作り物の採点が失敗する（長すぎるとみなす）行の字数。fix の例の長い文で「点数なし」が出る
FAKE_MAX_CHARS = 48
# 作り物の採点: 字ごとの重み（整数）の合計を 4 で割る（浮動小数の和の足し方に左右されない）
FAKE_MODULUS = 23
FAKE_MULTIPLIER = 7
FAKE_NON_ASCII_BONUS = 8
FAKE_DIVISOR = 4.0
# 別の決まりで通す例の間隔（fix・user_fix の番号）
ISOLATED_EVERY = 5
DELTA_ZERO_EVERY = 7
TOKEN_NORM_EVERY = 11
# 記録が文と合わないとき（契約 6）に、fixer の出力の代わりに使う文
UNJUDGED_PLACEHOLDER = "<fixer output>"
DEFAULT = {"delta": 2.0, "norm": NORM_TOTAL, "mode": MODE_LEAVE_ONE_OUT}


def fake_score(text: str) -> LineScore:
    """文字から決まる点数。長い行は失敗する（モデルの「長すぎる」の代わり）。"""
    if len(text) > FAKE_MAX_CHARS:
        raise ValueError("too long")
    total = sum((ord(ch) * FAKE_MULTIPLIER) % FAKE_MODULUS + (FAKE_NON_ASCII_BONUS if ord(ch) > 127 else 0)
                for ch in text)
    return LineScore(-total / FAKE_DIVISOR, tokens=max(len(text) // 2, 1), chars=len(text),
                     end_log_prob=-(len(text) % 5) / 2.0)


class Counting:
    def __init__(self):
        self.calls = 0

    def score(self, text):
        self.calls += 1
        return fake_score(text)


def judged_case(source, records, unjudged, rule_spec):
    """judge_row と同じ流れ: 判定つきの記録と、作り直した出力（合わなければ fixer の出力のまま）。"""
    scorer = Counting()
    rule = JudgeRule(delta=rule_spec["delta"], norm=rule_spec["norm"])
    judged = judge_records(source, records, scorer, rule, rule_spec["mode"])
    try:
        output = apply_records(source, judged)
    except ValueError:
        output = unjudged
    return {
        "rule": rule_spec,
        "records": [{"chosen": r.get("chosen"), "reason": r.get("reason"), "judge": r.get("judge")} for r in judged],
        "output": output,
        "calls": scorer.calls,
    }


def rule_specs(index):
    specs = [DEFAULT]
    if index % ISOLATED_EVERY == 0:
        specs.append({**DEFAULT, "mode": MODE_ISOLATED})
    if index % DELTA_ZERO_EVERY == 0:
        specs.append({**DEFAULT, "delta": 0.0})
    if index % TOKEN_NORM_EVERY == 0:
        specs.append({**DEFAULT, "norm": NORM_TOKEN})
    return specs


def fix_cases(golden):
    cases = []
    for key in ("fix", "user_fix"):
        for index, case in enumerate(golden[key]):
            for spec in rule_specs(index):
                found = judged_case(case["source"], case["records"], case["output"], spec)
                cases.append({"key": key, "index": index, **found})
    return cases


def record(start, end, chosen, *, absorb=(0, 0), punct="", punct_before="", respell=None, guard=None):
    r = {"chosen": chosen, "orig_start": start, "orig_end": end, "absorb": list(absorb),
         "punct": punct, "punct_before": punct_before}
    if respell is not None:
        r["respell"] = respell
    if guard is not None:
        r["guard"] = guard
    return r


# 手で作った記録（eval/tests/test_romaji_full_judge.py の例と、このために作ったもの）
SYNTHETIC = [
    ("kyouha ame. ashita hare", [record(0, 6, "今日は"), record(12, 18, "明日"), record(19, 23, "晴れ")]),
    ("kyouha ame. tenki", [record(7, 10, "雨", absorb=(1, 0), punct="。")]),
    ("abc, desu", [record(5, 9, "です", absorb=(1, 0), punct_before="、")]),
    ("githubwotsukau", [record(6, 14, "を使う", respell="GitHub")]),
    ("github wotsukau", [record(7, 15, "を使う", absorb=(1, 0), respell="GitHub")]),
    ("gitlabwotsukau", [record(6, 14, "を使う", respell="GitHub")]),
    ("abc", [record(0, 3, None), {"run": "", "chosen": None, "reason": "invalid-text"}]),
    ("abcdef", [record(0, 4, "x"), record(2, 6, "y")]),
    ("hello\nkyouha", [record(6, 12, "今日は")]),
    ("x\n ", [record(0, 1, "")]),
    ("kyouha", [record(0, 6, "今日は")]),
    ("kyouha ame", [record(0, 6, "今日は"), {**record(7, 10, None), "best": "雨", "margin": 1.0}]),
    ("Tokyo to wakaru", [record(6, 8, "と", guard=True), record(9, 15, "分かる")]),
    ("Tokyo to aa", [record(6, 8, "と", guard=True), record(9, 11, "ああ")]),
    ("kyouha, ame", [record(0, 6, "今日は", punct="、"), record(8, 11, "雨", absorb=(1, 0))]),
    ("kyouha\name desu", [record(0, 6, "今日は"), record(7, 10, "雨"), record(11, 15, "です")]),
    ("　kyouha", [record(1, 7, "今日は")]),
    ("aaaa", [record(1, 9, "x")]),
    ("watashi ha " + "a" * 60, [record(0, 7, "私"), record(8, 10, "は")]),
    ("one, two, three", [record(0, 3, "ワン", punct="、"), record(5, 8, "ツー", absorb=(1, 0), punct="、"),
                         record(10, 15, "スリー", absorb=(1, 0))]),
    ("1,2 kai", [record(4, 7, "回", absorb=(1, 0))]),
    ("abc", [record(7, 9, "x")]),  # 並びの始まりが文の外（契約 6）
]


def one_run_per_line(lines, offset=0):
    """1行に1つずつ並び（行頭の k → カ）がある文と記録（位置は offset から）。"""
    records, start = [], offset
    for line in lines:
        records.append(record(start, start + 1, "カ"))
        start += len(line) + 1
    return "\n".join(lines), records


def limit_cases():
    """上限に届く例: 字数（ちょうど・1字超え）と、呼び出しの数（並びの境目で切る・並びの途中で切る）。"""
    long_text = "kyouha\n" + "a" * (MAX_JUDGE_CHARS - 7)
    numbered = [f"k{i:02d}" for i in range(MAX_JUDGE_CALLS // 2 + 4)]
    cut_text, cut_records = one_run_per_line([f"k{i:02d}" for i in range(1, 16)] + ["k01"], offset=3)
    return [
        (long_text, [record(0, 6, "今日は")]),
        (long_text + "a", [record(0, 6, "今日は")]),
        one_run_per_line(numbered),
        ("ab\n" + cut_text, [record(0, 1, "ア"), record(1, 2, "イ")] + cut_records),
    ]


def synthetic_cases():
    cases = []
    for source, records in SYNTHETIC + limit_cases():
        try:
            unjudged = apply_records(source, records)
        except ValueError:
            unjudged = UNJUDGED_PLACEHOLDER
        for spec in (DEFAULT, {**DEFAULT, "mode": MODE_ISOLATED}):
            cases.append({"source": source, "records_in": records, "unjudged": unjudged,
                          **judged_case(source, records, unjudged, spec)})
    return cases


def summary(cases):
    verdicts = Counter(r["judge"]["verdict"] for c in cases for r in c["records"] if r["judge"])
    boundary = sum(1 for c in cases for r in c["records"]
                   if r["judge"] and r["judge"]["diff"] == -c["rule"]["delta"])
    passed = sum(1 for c in cases if not any(r["judge"] for r in c["records"]) and c["calls"] == 0)
    return {"verdicts": dict(verdicts), "diff_at_minus_delta": boundary, "no_judge": passed}


def main():
    golden = json.loads(FIX_GOLDEN.read_text(encoding="utf-8"))
    record_out = {"fake": {"max_chars": FAKE_MAX_CHARS, "modulus": FAKE_MODULUS, "multiplier": FAKE_MULTIPLIER,
                           "non_ascii_bonus": FAKE_NON_ASCII_BONUS, "divisor": FAKE_DIVISOR},
                  "fix": fix_cases(golden), "synthetic": synthetic_cases()}
    record_out["summary"] = summary(record_out["fix"] + record_out["synthetic"])
    OUT_PATH.write_text(json.dumps(record_out, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    print(f"{OUT_PATH}: fix {len(record_out['fix'])} synthetic {len(record_out['synthetic'])} {record_out['summary']}")


if __name__ == "__main__":
    main()
