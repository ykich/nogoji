"""全文ローマ字の段階の、Rust の出力（examples/run_romaji_full.rs）と Python の出力（romaji_full_eval run）を行ごとに比べる。

使い方（リポジトリの根で。標準ライブラリだけ）:
    python3 crates/nogoji-model/tools/diff_romaji_full.py \
        eval/outputs/romaji-full/v21.jsonl data/rust-model/rust-romaji-full__dev.jsonl

行は並びの順でつなぐ（dev の id は重複するので id ではつながない。id と source が同じことは確かめる）。
Rust の行が少なければ（--limit）、頭からその行数だけ比べる。文は表示しない（--show で、違った行の source と出力を表示）。
比べるもの:
- 文の出力（output）は完全一致
- 並びの記録は、数と、run・chosen・best・absorb・punct・punct_before・orig_start・orig_end・line・guard・
  multi_caps・respell・segmentations・usable・invalid_conversions・duplicate_conversions・reading_mismatches・
  候補の表記の並びを完全一致。
  reason は完全一致（"overflow: …" は頭だけ）。margin・original_lm・候補の lm は差 --tolerance（既定 0.05。Metal の計算の違いで 0.01 程度ずれる）まで許す
- 判定役（run --judge と run_romaji_full --judge）の出力なら、判定の前の出力（output_unjudged）も完全一致、
  記録の judge は、あるかどうかと verdict を完全一致、before・after・diff は差 --tolerance まで許す（最大の差を表示する）
- latency_ms は比べない
"""

import argparse
import json
from collections import Counter

EXACT_FIELDS = ("run", "chosen", "best", "absorb", "punct", "punct_before", "orig_start", "orig_end", "line", "guard",
                "multi_caps", "respell", "segmentations", "usable", "invalid_conversions", "duplicate_conversions",
                "reading_mismatches")
FLOAT_FIELDS = ("margin", "original_lm")
JUDGE_FLOAT_FIELDS = ("before", "after", "diff")
OVERFLOW = "overflow:"


def read(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def reason(record):
    value = record.get("reason")
    return OVERFLOW if isinstance(value, str) and value.startswith(OVERFLOW) else value


def close(a, b, tolerance):
    if a is None or b is None:
        return a is b
    return abs(a - b) <= tolerance


def judge_diffs(py, rs, tolerance, stats):
    """記録1組の judge（判定役）の、違った欄の名前。"""
    a, b = py.get("judge"), rs.get("judge")
    if a is None or b is None:
        return [] if a is b else ["judge"]
    diffs = ["judge.verdict"] if a["verdict"] != b["verdict"] else []
    for field in JUDGE_FLOAT_FIELDS:
        if a[field] is not None and b[field] is not None:
            stats[f"judge.{field}"] = max(stats.get(f"judge.{field}", 0.0), abs(a[field] - b[field]))
        if not close(a[field], b[field], tolerance):
            diffs.append(f"judge.{field}")
    return diffs


def record_diffs(py, rs, tolerance, stats):
    """記録1組の、違った欄の名前。"""
    diffs = [f for f in EXACT_FIELDS if py.get(f) != rs.get(f)]
    diffs += judge_diffs(py, rs, tolerance, stats)
    if reason(py) != reason(rs):
        diffs.append("reason")
    for field in FLOAT_FIELDS:
        a, b = py.get(field), rs.get(field)
        if a is not None and b is not None:
            stats[field] = max(stats.get(field, 0.0), abs(a - b))
        if not close(a, b, tolerance):
            diffs.append(field)
    py_options, rs_options = py.get("options", []), rs.get("options", [])
    if [o["text"] for o in py_options] != [o["text"] for o in rs_options]:
        diffs.append("options.text")
    else:
        for a, b in zip(py_options, rs_options):
            stats["options.lm"] = max(stats.get("options.lm", 0.0), abs(a["lm"] - b["lm"]))
        if any(not close(a["lm"], b["lm"], tolerance) for a, b in zip(py_options, rs_options)):
            diffs.append("options.lm")
    return diffs


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("python")
    parser.add_argument("rust")
    parser.add_argument("--tolerance", type=float, default=0.05)
    parser.add_argument("--show", action="store_true", help="違った行の source と出力を表示する")
    args = parser.parse_args()
    py_all = read(args.python)
    rs_rows = read(args.rust)
    if len(rs_rows) > len(py_all):
        raise SystemExit(f"Rust の行（{len(rs_rows)}）が Python の行（{len(py_all)}）より多い")
    fields, stats = Counter(), {}
    output_diff, record_diff = [], []
    for number, (py, rs) in enumerate(zip(py_all, rs_rows), start=1):
        if py["id"] != rs["id"] or py["source"] != rs["source"]:
            raise SystemExit(f"{number} 行目: id か source が違う（同じ dev から作った出力か確かめる）")
        if py["output"] != rs["output"]:
            output_diff.append(number)
        if ("output_unjudged" in py) != ("output_unjudged" in rs) or py.get("output_unjudged") != rs.get("output_unjudged"):
            fields["output_unjudged"] += 1
        if len(py["records"]) != len(rs["records"]):
            fields["records.count"] += 1
            record_diff.append(number)
            continue
        diffs = [d for a, b in zip(py["records"], rs["records"]) for d in record_diffs(a, b, args.tolerance, stats)]
        fields.update(set(diffs))
        if diffs:
            record_diff.append(number)
    total = len(rs_rows)
    print(f"行 {total}（Python {len(py_all)}）")
    print(f"output が同じ: {total - len(output_diff)}/{total}　違う: {len(output_diff)}")
    print(f"記録がどこか違う行: {len(record_diff)}/{total}")
    for field, count in fields.most_common():
        print(f"  {field}: {count} 行")
    for field, value in sorted(stats.items()):
        print(f"  最大の差 {field}: {value:.4f}")
    for number in output_diff:
        py, rs = py_all[number - 1], rs_rows[number - 1]
        print(f"output が違う: {number} 行目（{rs['id']}）")
        if args.show:
            print(f"    source {py['source']!r}\n    python {py['output']!r}\n    rust   {rs['output']!r}")


if __name__ == "__main__":
    main()
